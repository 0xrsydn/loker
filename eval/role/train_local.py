#!/usr/bin/env python3
"""Train loker's local role classifier (TF-IDF + one-vs-rest LinearSVC) and
write it as an LKRM v1 model file. Run by hand; not part of CI. Needs numpy,
scipy and scikit-learn:

  nix-shell -p 'python3.withPackages(p: [p.numpy p.scipy p.scikit-learn])' --run "python3 eval/role/train_local.py --eval-fresh"

Training data: the Opus labels for eval/role/sample.json (text from
snapshot.db), plus Jev answers (role_answers joined by classify::answer_key)
in eval/role/snapshot-jev.db, .loker-dev/loker.db when present, and every
--extra-db. Jobs that match an --exclude job (default eval/role/fresh.json)
by id, canonical_url, answer_key or normalised (title, company) are dropped,
and zero overlap on all four keys is asserted before fitting.

Features, three blocks of sublinear TF x smooth IDF, each L2-normalised:
  doc_word_1_2        word 1-2 grams of "title\\ncategory\\n" + the first 1200
                      chars of the whitespace-collapsed description
  title_cat_word_1_3  word 1-3 grams of "title category"
  title_char_wb_2_5   2-5 char grams of each title word padded as " word "
Words: ASCII-lowercased text split on anything not [0-9a-z], 2+ chars.

Model: OvR LinearSVC (C=0.3), weights quantised per class to int8 and kept
where |w| >= 0.05 max|w| (sparse-int8-rel05). Softmax temperature T is fit by
NLL on company-grouped 3-fold out-of-fold scores, refitting the vectoriser
and quantising inside each fold. --eval-fresh scores fresh.json afterwards;
fresh.json never feeds training or calibration.

LKRM v1: zlib (level 9) over a little-endian payload: b"LKRM", u32 format 1,
u32 vocabulary version, u16-prefixed model id, f32 temperature, f32
min_margin, u16 classes (u16-prefixed ids), u8 blocks, then per block u32
features, u16-prefixed tokens (sorted) and f32 IDF; f32 biases; f32 scales;
per class u32 nnz, nnz u16 global feature indices, nnz i8 weights.
"""
import argparse, hashlib, json, math, os, re, sqlite3, struct, subprocess, sys, tempfile, time, warnings, zlib
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

import numpy as np
import scipy.sparse as sp
from scipy.optimize import minimize_scalar
from sklearn.exceptions import ConvergenceWarning
from sklearn.model_selection import GroupKFold
from sklearn.svm import LinearSVC

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
ROLE_VERSION = 1
QUESTION = 1
PROMPT_VERSION = "v1"
FORMAT_VERSION = 1
MAGIC = b"LKRM"
DESC_CHARS = 1200
ANSWER_DESC_CHARS = 800
SVC_C, SVC_TOL, SVC_MAX_ITER = 0.3, 1e-3, 2000
REL_KEEP = 0.05
MIN_MARGIN = -0.45
FOLDS = 3
RARE_BELOW = 5
THRESHOLDS = (0.35, 0.70)
ABSENT_SCORE = -1e9
BLOCKS = (
    ("doc_word_1_2", 2, 0.9, 8000),
    ("title_cat_word_1_3", 1, 1.0, 4000),
    ("title_char_wb_2_5", 2, 1.0, 4000),
)

warnings.filterwarnings("ignore", category=ConvergenceWarning)

B3_IV = (0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19)
B3_PERM = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
B3_G = ((0, 4, 8, 12, 0, 1), (1, 5, 9, 13, 2, 3), (2, 6, 10, 14, 4, 5), (3, 7, 11, 15, 6, 7),
        (0, 5, 10, 15, 8, 9), (1, 6, 11, 12, 10, 11), (2, 7, 8, 13, 12, 13), (3, 4, 9, 14, 14, 15))
B3_CHUNK_START, B3_CHUNK_END, B3_PARENT, B3_ROOT = 1, 2, 4, 8
M32 = 0xFFFFFFFF


def rotr(v, n):
    return ((v >> n) | (v << (32 - n))) & M32


def b3_compress(cv, m, counter, block_len, flags):
    s = list(cv) + list(B3_IV[:4]) + [counter & M32, (counter >> 32) & M32, block_len, flags]
    m = list(m)
    for r in range(7):
        for a, b, c, d, x, y in B3_G:
            s[a] = (s[a] + s[b] + m[x]) & M32
            s[d] = rotr(s[d] ^ s[a], 16)
            s[c] = (s[c] + s[d]) & M32
            s[b] = rotr(s[b] ^ s[c], 12)
            s[a] = (s[a] + s[b] + m[y]) & M32
            s[d] = rotr(s[d] ^ s[a], 8)
            s[c] = (s[c] + s[d]) & M32
            s[b] = rotr(s[b] ^ s[c], 7)
        if r < 6:
            m = [m[i] for i in B3_PERM]
    return [s[i] ^ s[i + 8] for i in range(8)]


def b3_chunk(data, index, root):
    cv = list(B3_IV)
    blocks = [data[i:i + 64] for i in range(0, len(data), 64)] or [b""]
    for n, blk in enumerate(blocks):
        last = n == len(blocks) - 1
        flags = (B3_CHUNK_START if n == 0 else 0) | (B3_CHUNK_END if last else 0) | (B3_ROOT if root and last else 0)
        cv = b3_compress(cv, struct.unpack("<16I", blk.ljust(64, b"\0")), index, len(blk), flags)
    return cv


def b3_subtree(data, first_chunk, root):
    if len(data) <= 1024:
        return b3_chunk(data, first_chunk, root)
    chunks = (len(data) + 1023) // 1024
    left_chunks = 1 << ((chunks - 1).bit_length() - 1)
    left = b3_subtree(data[:left_chunks * 1024], first_chunk, False)
    right = b3_subtree(data[left_chunks * 1024:], first_chunk + left_chunks, False)
    return b3_compress(list(B3_IV), left + right, 0, 64, B3_PARENT | (B3_ROOT if root else 0))


def blake3_hex(data):
    return struct.pack("<8I", *b3_subtree(data, 0, True)).hex()


RUST_WS = re.compile("[\t\n\x0b\x0c\r \x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+")
NON_WORD = re.compile(rb"[^0-9a-z]+")


def collapsed_prefix(text, limit):
    return " ".join(w for w in RUST_WS.split(text) if w)[:limit]


def answer_key(job):
    state = {"title": job["title"], "company": job["company"], "category": job.get("category") or "",
             "description": collapsed_prefix(job.get("descriptionMd") or "", ANSWER_DESC_CHARS)}
    seed = f"{ROLE_VERSION}|{QUESTION}|" + json.dumps(state, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    return blake3_hex(seed.encode("utf-8"))[:32]


def doc_text(title, category, desc):
    return f"{title}\n{category}\n{collapsed_prefix(desc, DESC_CHARS)}"


def ascii_words(text):
    return [w.decode("ascii") for w in NON_WORD.split(text.encode("utf-8").lower()) if len(w) >= 2]


def word_ngrams(words, lo, hi):
    return [" ".join(words[i:i + n]) for n in range(lo, hi + 1) for i in range(len(words) - n + 1)]


def char_wb_grams(words):
    out = []
    for w in words:
        p = f" {w} "
        out += [p[i:i + n] for n in range(2, 6) for i in range(len(p) - n + 1)]
    return out


def block_terms(title, category, desc):
    return (Counter(word_ngrams(ascii_words(doc_text(title, category, desc)), 1, 2)),
            Counter(word_ngrams(ascii_words(f"{title} {category}"), 1, 3)),
            Counter(char_wb_grams(ascii_words(title))))


def norm_text(s):
    return re.sub(r"[^0-9a-z]+", " ", (s or "").lower()).strip()


def ro(path):
    return sqlite3.connect(f"file:{path}?mode=ro", uri=True)


def load_jobs(db, ids=None):
    c = ro(db)
    if ids is None:
        rows = c.execute("SELECT id, job FROM canonical_jobs ORDER BY id").fetchall()
    else:
        rows = []
        for jid in ids:
            r = c.execute("SELECT id, job FROM canonical_jobs WHERE id = ?", (jid,)).fetchone()
            if not r:
                sys.exit(f"{jid} is not in {db}")
            rows.append(r)
    return [(jid, json.loads(raw)) for jid, raw in rows]


def role_answers(db):
    c = ro(db)
    if not c.execute("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'role_answers'").fetchone():
        return {}
    return {k: json.loads(a) for k, a in c.execute("SELECT key, answer FROM role_answers WHERE model NOT LIKE 'local/%'")}


def record(jid, job, label, source):
    return {"id": jid, "url": job.get("canonicalUrl") or "", "akey": answer_key(job),
            "tc": f"{norm_text(job.get('title'))}|{norm_text(job.get('company'))}",
            "company_group": norm_text(job.get("company")),
            "title": job["title"], "company": job["company"], "category": job.get("category") or "",
            "desc": job.get("descriptionMd") or "", "label": label, "source": source}


LEAK_KEYS = ("id", "url", "akey", "tc")


def load_set(path):
    meta = json.load(open(path))
    ids = meta["ids"] if isinstance(meta, dict) else meta
    db = os.path.join(os.path.dirname(path), meta["db"]) if isinstance(meta, dict) else os.path.join(HERE, "snapshot.db")
    return ids, db


def build_training(args):
    lk = lambda jid: f"{PROMPT_VERSION}|{ROLE_VERSION}|{jid}"
    ex_ids, ex_db = load_set(args.exclude)
    excluded = [record(j, job, None, "exclude") for j, job in load_jobs(ex_db, ex_ids)]
    ex_keys = {k: {r[k] for r in excluded if r[k]} for k in LEAK_KEYS}
    print(f"exclude: {len(excluded)} jobs from {os.path.relpath(args.exclude, REPO)} ({os.path.basename(ex_db)})")

    opus = json.load(open(os.path.join(HERE, "labels-opus.json")))
    sample_ids, sample_db = load_set(os.path.join(HERE, "sample.json"))
    candidates = []
    for j, job in load_jobs(sample_db, sample_ids):
        lab = opus.get(lk(j))
        if lab:
            candidates.append(record(j, job, lab["primary"], "opus:sample.json"))
    opus_counts = Counter(r["label"] for r in candidates)
    jev_dbs = [os.path.join(HERE, "snapshot-jev.db"), os.path.join(REPO, ".loker-dev", "loker.db")]
    for db in jev_dbs + [os.path.abspath(p) for p in args.extra_db]:
        if not os.path.exists(db):
            print(f"  skipping missing {os.path.relpath(db, REPO)}")
            continue
        ans = role_answers(db)
        n_job = n_ans = 0
        for j, job in load_jobs(db):
            n_job += 1
            rec = record(j, job, None, f"jev:{os.path.relpath(db, REPO)}")
            a = ans.get(rec["akey"])
            if a:
                n_ans += 1
                rec["label"] = a["choice"]
                candidates.append(rec)
        print(f"  {os.path.relpath(db, REPO)}: {n_job} jobs, {len(ans)} answers, {n_ans} joined by answer_key")

    stats, train, seen = {}, [], {k: set() for k in ("id", "url", "akey")}
    for r in candidates:
        s = stats.setdefault(r["source"], Counter())
        s["candidates"] += 1
        hits = [k for k in LEAK_KEYS if r[k] and r[k] in ex_keys[k]]
        for k in hits:
            s[f"leak_{k}"] += 1
        if hits:
            s["leak"] += 1
            continue
        if any(r[k] and r[k] in seen[k] for k in seen):
            s["duplicate"] += 1
            continue
        for k in seen:
            if r[k]:
                seen[k].add(r[k])
        s["kept"] += 1
        train.append(r)
    print(f"  {'source':36} {'cand':>6} {'leak':>5} {'id':>4} {'url':>4} {'akey':>5} {'t+c':>5} {'dup':>5} {'kept':>6}")
    for src, s in stats.items():
        print(f"  {src:36} {s['candidates']:6} {s['leak']:5} {s['leak_id']:4} {s['leak_url']:4} "
              f"{s['leak_akey']:5} {s['leak_tc']:5} {s['duplicate']:5} {s['kept']:6}")
    overlap = {k: len({r[k] for r in train if r[k]} & ex_keys[k]) for k in LEAK_KEYS}
    print("  overlap with exclude after filtering: " + ", ".join(f"{k}={v}" for k, v in overlap.items()))
    assert not any(overlap.values()), f"LEAK: training set overlaps {args.exclude}: {overlap}"
    return train, excluded, ex_db, opus_counts


class Vectorizer:
    def __init__(self, terms):
        n = len(terms)
        self.vocab, self.index, self.idf = [], [], []
        for b, (_, min_df, max_df, max_features) in enumerate(BLOCKS):
            tf, df = Counter(), Counter()
            for t in terms:
                tf.update(t[b])
                df.update(t[b].keys())
            cand = sorted((w for w, d in df.items() if min_df <= d <= max_df * n), key=lambda w: (-tf[w], w))
            keep = sorted(cand[:max_features])
            self.vocab.append(keep)
            self.index.append({w: i for i, w in enumerate(keep)})
            self.idf.append(np.array([math.log((1 + n) / (1 + df[w])) + 1 for w in keep], dtype=np.float32))
        self.sizes = [len(v) for v in self.vocab]
        self.offsets = np.concatenate([[0], np.cumsum(self.sizes)[:-1]]).astype(int).tolist()
        self.n_features = sum(self.sizes)

    def transform(self, terms):
        return sparse_rows([row_features(self.index, self.idf, self.offsets, t) for t in terms], self.n_features)


def row_features(index, idf, offsets, terms):
    out = []
    for b in range(len(BLOCKS)):
        entries = sorted((index[b][w], c) for w, c in terms[b].items() if w in index[b])
        vals = [(1.0 + math.log(c)) * float(idf[b][i]) for i, c in entries]
        norm = math.sqrt(sum(v * v for v in vals))
        out += [(offsets[b] + i, v / norm if norm > 0 else v) for (i, _), v in zip(entries, vals)]
    return out


def sparse_rows(rows, n_features):
    indptr = np.cumsum([0] + [len(r) for r in rows])
    indices = np.array([i for r in rows for i, _ in r], dtype=np.int64)
    data = np.array([v for r in rows for _, v in r], dtype=np.float64)
    return sp.csr_matrix((data, indices, indptr), shape=(len(rows), n_features))


def fit_ovr(X, y, classes, pool):
    def one(c):
        yb = (y == c).astype(np.int32)
        if yb.sum() == 0:
            return None
        m = LinearSVC(C=SVC_C, tol=SVC_TOL, max_iter=SVC_MAX_ITER, random_state=0).fit(X, yb)
        return m.coef_.ravel().astype(np.float64), float(m.intercept_[0]), int(m.n_iter_ >= SVC_MAX_ITER)
    res = list(pool.map(one, classes))
    W = np.zeros((len(classes), X.shape[1]))
    b = np.full(len(classes), ABSENT_SCORE)
    present = np.zeros(len(classes), bool)
    unconverged = 0
    for k, r in enumerate(res):
        if r:
            W[k], b[k], u = r
            present[k] = True
            unconverged += u
    return W, b, present, unconverged


def quantize(W, b, present):
    amax = np.abs(W).max(1)
    scale = np.where(amax > 0, amax / 127.0, 1.0).astype(np.float32)
    Wq = np.clip(np.rint(W / scale.astype(np.float64)[:, None]), -127, 127).astype(np.int8)
    keep = (np.abs(W) >= REL_KEEP * amax[:, None]) & (Wq != 0) & present[:, None]
    Wq = np.where(keep, Wq, 0).astype(np.int8)
    return {"Wq": Wq, "scale": scale, "bias": b.astype(np.float32), "present": present}


def q_scores(q, X):
    Weff = sp.csr_matrix(q["Wq"].astype(np.float64) * q["scale"].astype(np.float64)[:, None])
    S = np.asarray((X @ Weff.T).todense()) + q["bias"].astype(np.float64)[None, :]
    S[:, ~q["present"]] = ABSENT_SCORE
    return S


def softmax(S, T):
    z = S * T
    z = z - z.max(1, keepdims=True)
    P = np.exp(z)
    return P / P.sum(1, keepdims=True)


def fit_temperature(S, yidx):
    def nll(logT):
        P = softmax(S, math.exp(logT))
        return -np.log(np.maximum(P[np.arange(len(yidx)), yidx], 1e-12)).mean()
    return float(np.float32(math.exp(minimize_scalar(nll, bounds=(math.log(0.05), math.log(500)), method="bounded").x)))


def calibrate(terms, y, groups, classes, pool):
    oof = np.full((len(y), len(classes)), ABSENT_SCORE)
    reachable = np.zeros(len(y), bool)
    yidx = np.searchsorted(classes, y)
    for k, (trn, val) in enumerate(GroupKFold(FOLDS).split(np.zeros(len(y)), y, groups)):
        vec = Vectorizer([terms[i] for i in trn])
        Xtr, Xva = vec.transform([terms[i] for i in trn]), vec.transform([terms[i] for i in val])
        W, b, present, unconverged = fit_ovr(Xtr, y[trn], classes, pool)
        q = quantize(W, b, present)
        oof[val] = q_scores(q, Xva)
        reachable[val] = present[yidx[val]]
        acc = (oof[val].argmax(1) == yidx[val]).mean()
        print(f"  fold {k}: train {len(trn)} ({len(set(groups[trn]))} companies), val {len(val)} "
              f"({len(set(groups[val]))} companies), {vec.n_features} features, {present.sum()} classes, "
              f"{unconverged} unconverged, val acc {acc:.1%}")
    acc = float((oof.argmax(1) == yidx).mean())
    T = fit_temperature(oof[reachable], yidx[reachable])
    return T, acc, int((~reachable).sum()), oof, yidx


def pack_str(s):
    b = s.encode("utf-8")
    assert len(b) <= 0xFFFF, s
    return struct.pack("<H", len(b)) + b


def serialize(model_id, T, classes, vec, q):
    if vec.n_features > 0xFFFF:
        sys.exit(f"{vec.n_features} features do not fit u16 feature indices (max 65535)")
    parts = [MAGIC, struct.pack("<II", FORMAT_VERSION, ROLE_VERSION), pack_str(model_id),
             struct.pack("<ff", T, MIN_MARGIN), struct.pack("<H", len(classes))]
    parts += [pack_str(c) for c in classes]
    parts.append(struct.pack("<B", len(BLOCKS)))
    for words, idf in zip(vec.vocab, vec.idf):
        parts.append(struct.pack("<I", len(words)))
        parts += [pack_str(w) for w in words]
        parts.append(idf.astype("<f4").tobytes())
    parts += [q["bias"].astype("<f4").tobytes(), q["scale"].astype("<f4").tobytes()]
    for c in range(len(classes)):
        idx = np.nonzero(q["Wq"][c])[0]
        parts += [struct.pack("<I", len(idx)), idx.astype("<u2").tobytes(), q["Wq"][c, idx].astype("i1").tobytes()]
    return zlib.compress(b"".join(parts), 9)


class Reader:
    def __init__(self, data):
        self.data, self.pos = data, 0

    def take(self, n):
        assert self.pos + n <= len(self.data), "truncated LKRM payload"
        out = self.data[self.pos:self.pos + n]
        self.pos += n
        return out

    def unpack(self, fmt):
        return struct.unpack(fmt, self.take(struct.calcsize(fmt)))

    def string(self):
        (n,) = self.unpack("<H")
        return self.take(n).decode("utf-8")

    def array(self, dtype, n):
        return np.frombuffer(self.take(np.dtype(dtype).itemsize * n), dtype=dtype)


def parse_lkrm(blob):
    r = Reader(zlib.decompress(blob))
    assert r.take(4) == MAGIC, "bad magic"
    fmt, vocab_version = r.unpack("<II")
    m = {"format_version": fmt, "vocab_version": vocab_version, "model_id": r.string()}
    m["temperature"], m["min_margin"] = r.unpack("<ff")
    (nc,) = r.unpack("<H")
    m["classes"] = [r.string() for _ in range(nc)]
    (nb,) = r.unpack("<B")
    m["vocab"], m["idf"] = [], []
    for _ in range(nb):
        (nf,) = r.unpack("<I")
        m["vocab"].append([r.string() for _ in range(nf)])
        m["idf"].append(r.array("<f4", nf))
    m["bias"], m["scale"] = r.array("<f4", nc), r.array("<f4", nc)
    m["weights"] = []
    for _ in range(nc):
        (nnz,) = r.unpack("<I")
        m["weights"].append((r.array("<u2", nnz), r.array("i1", nnz)))
    assert r.pos == len(r.data), f"{len(r.data) - r.pos} trailing bytes"
    return m


class FileScorer:
    def __init__(self, m):
        self.m = m
        self.index = [{w: i for i, w in enumerate(v)} for v in m["vocab"]]
        sizes = [len(v) for v in m["vocab"]]
        self.offsets = [sum(sizes[:b]) for b in range(len(sizes))]
        self.W = np.zeros((len(m["classes"]), sum(sizes)))
        for c, (idx, val) in enumerate(m["weights"]):
            self.W[c, idx.astype(np.int64)] = val.astype(np.float64) * float(m["scale"][c])
        self.bias = m["bias"].astype(np.float64)

    def scores(self, title, category, desc):
        row = row_features(self.index, self.m["idf"], self.offsets, block_terms(title, category, desc))
        idx = np.array([i for i, _ in row], dtype=np.int64)
        val = np.array([v for _, v in row], dtype=np.float64)
        return self.bias + (self.W[:, idx] @ val if len(idx) else 0.0), len(idx)

    def predict(self, title, category, desc):
        s, nnz = self.scores(title, category, desc)
        p = softmax(s[None, :], self.m["temperature"])[0]
        best = int(np.argmax(s))
        order = sorted(range(len(p)), key=lambda k: (-p[k], k))[:3]
        return {"choice": self.m["classes"][best], "confidence": float(p[best]), "margin": float(s[best]),
                "top": [[self.m["classes"][k], float(p[k])] for k in order], "features": nnz}


def self_check(path, model_id, T, classes, vec, q, recs, S_mem):
    m = parse_lkrm(open(path, "rb").read())
    assert (m["format_version"], m["vocab_version"], m["model_id"]) == (FORMAT_VERSION, ROLE_VERSION, model_id)
    assert m["temperature"] == np.float32(T) and m["min_margin"] == np.float32(MIN_MARGIN)
    assert m["classes"] == list(classes) and m["vocab"] == vec.vocab
    assert all(np.array_equal(a, b) for a, b in zip(m["idf"], vec.idf))
    assert np.array_equal(m["bias"], q["bias"]) and np.array_equal(m["scale"], q["scale"])
    dense = np.zeros_like(q["Wq"])
    for c, (idx, val) in enumerate(m["weights"]):
        dense[c, idx.astype(np.int64)] = val
    assert np.array_equal(dense, q["Wq"]), "quantised weights differ after the round trip"
    fs = FileScorer(m)
    S_file = np.vstack([fs.scores(r["title"], r["category"], r["desc"])[0] for r in recs])
    diff = float(np.abs(S_file - S_mem).max())
    assert diff < 1e-6, f"file scores differ from in-memory quantised scores by {diff}"
    print(f"self-check: parsed {path} from raw bytes; header, vocabulary, IDF, biases, scales and int8 weights "
          f"bit-exact; scores of {len(recs)} jobs match in-memory quantised scores (max |diff| {diff:.2e})")
    return fs


def vocabulary_tree():
    binary = os.path.join(REPO, "target", "release", "loker")
    with tempfile.TemporaryDirectory(prefix="loker-train-") as home:
        out = subprocess.run([binary, "roles", "--json"], env={**os.environ, "LOKER_HOME": home},
                             capture_output=True, text=True, check=True).stdout
    v = json.loads(out)
    assert v["vocabularyVersion"] == ROLE_VERSION, v["vocabularyVersion"]
    return {r["id"]: ([r["family"]] if r.get("family") else []) + r.get("alsoIn", []) for r in v["roles"]}


def within(parents, a, b):
    return a == b or any(within(parents, p, b) for p in parents.get(a, []))


def top_family(parents, r):
    while parents.get(r):
        r = parents[r][0]
    return r


def score_against(preds, gold, parents):
    c = Counter()
    for jid, g in gold.items():
        mine, want = preds[jid], g["primary"]
        c["exact"] += mine == want
        c["findable"] += (mine == want == "none") or (want != "none" and mine != "none" and within(parents, mine, want))
        c["family"] += (mine == want == "none") or (
            mine != "none" and want != "none" and top_family(parents, mine) == top_family(parents, want))
    return {k: c[k] / len(gold) for k in ("exact", "findable", "family")} | {"n": len(gold)}


def eval_fresh(fs, excluded, opus_counts):
    parents = vocabulary_tree()
    lk = lambda jid: f"{PROMPT_VERSION}|{ROLE_VERSION}|{jid}"
    opus = json.load(open(os.path.join(HERE, "labels-opus.json")))
    ds = json.load(open(os.path.join(HERE, "labels-deepseek.json")))
    t0 = time.perf_counter()
    pred = {r["id"]: fs.predict(r["title"], r["category"], r["desc"]) for r in excluded}
    ms = (time.perf_counter() - t0) * 1000 / len(excluded)
    choice = {j: p["choice"] for j, p in pred.items()}
    golds = {"Opus": {j: opus[lk(j)] for j in pred if lk(j) in opus},
             "DeepSeek": {j: ds[lk(j)] for j in pred if lk(j) in ds}}
    print(f"\n--eval-fresh: {len(pred)} jobs, scored from the parsed .lkrm in {ms:.2f} ms/job (pure Python)")
    for name, gold in golds.items():
        s = score_against(choice, gold, parents)
        print(f"  vs {name:8} (n={s['n']}): exact {s['exact']:.1%}  findable {s['findable']:.1%}  "
              f"same family {s['family']:.1%}")
    gold = golds["Opus"]
    rare = sorted({g["primary"] for g in gold.values() if opus_counts.get(g["primary"], 0) < RARE_BELOW})
    rare_ids = [j for j, g in gold.items() if g["primary"] in rare]
    hit = sum(choice[j] == gold[j]["primary"] for j in rare_ids)
    print(f"  rare (Opus class with <{RARE_BELOW} sample.json labels): {hit}/{len(rare_ids)} exact "
          f"({hit / max(1, len(rare_ids)):.0%}); classes: {', '.join(rare)}")
    conf = np.array([pred[j]["confidence"] for j in gold])
    correct = np.array([choice[j] == gold[j]["primary"] for j in gold], float)
    ece = sum(abs(conf[m].mean() - correct[m].mean()) * m.mean()
              for lo in np.linspace(0, 1, 10, endpoint=False) for m in [(conf > lo) & (conf <= lo + 0.1)] if m.any())
    print(f"  calibration vs Opus: mean confidence {conf.mean():.3f}, accuracy {correct.mean():.3f}, ECE {ece:.3f}")
    for t in THRESHOLDS:
        hi = conf >= t
        print(f"    conf >= {t:.2f}: {hi.sum():3} jobs ({hi.mean():.0%}), exact {correct[hi].mean():.1%} "
              f"(mean conf {conf[hi].mean():.3f}); below: {(~hi).sum():3} jobs, exact "
              f"{correct[~hi].mean() if (~hi).any() else float('nan'):.1%}")
    low = [j for j in gold if pred[j]["margin"] < MIN_MARGIN]
    print(f"    margin < {MIN_MARGIN}: {len(low)} jobs, exact "
          f"{sum(choice[j] == gold[j]['primary'] for j in low) / max(1, len(low)):.1%}")


def parity_fixture(path, lkrm_path, fs, recs):
    preds = [(r, fs.predict(r["title"], r["category"], r["desc"])) for r in sorted(recs, key=lambda r: r["id"])]
    picks = []

    def take(cands):
        for r, p in cands:
            if r["id"] not in {x[0]["id"] for x in picks}:
                picks.append((r, p))
                return

    take((r, p) for r, p in preds if len(collapsed_prefix(r["desc"], 10**9)) > DESC_CHARS
         and any(ord(ch) > 127 for ch in collapsed_prefix(r["desc"], DESC_CHARS)))
    take((r, p) for r, p in preds if not r["category"])
    take((r, p) for r, p in preds if p["margin"] < MIN_MARGIN)
    take(sorted(preds, key=lambda x: -x[1]["confidence"]))
    take((r, p) for r, p in sorted(preds, key=lambda x: x[1]["confidence"]) if p["choice"] not in {x[1]["choice"] for x in picks})
    blob = open(lkrm_path, "rb").read()
    out = {"model": os.path.relpath(lkrm_path, REPO), "sha256": hashlib.sha256(blob).hexdigest(),
           "modelId": fs.m["model_id"], "temperature": float(fs.m["temperature"]),
           "minMargin": float(fs.m["min_margin"]), "tolerance": 1e-6,
           "jobs": [{"id": r["id"], "title": r["title"], "category": r["category"], "descriptionMd": r["desc"],
                     "expected": p} for r, p in picks]}
    with open(path, "w") as f:
        json.dump(out, f, indent=1, ensure_ascii=False)
        f.write("\n")
    print(f"parity fixture: {len(picks)} jobs -> {path}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", default=os.path.join(REPO, "crates", "loker-core", "data", "role-model-v1.lkrm"))
    ap.add_argument("--model-id", default="local/tfidf-v1")
    ap.add_argument("--extra-db", action="append", default=[])
    ap.add_argument("--exclude", default=os.path.join(HERE, "fresh.json"))
    ap.add_argument("--parity-out")
    ap.add_argument("--eval-fresh", action="store_true")
    args = ap.parse_args()
    assert blake3_hex(b"") == "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    assert blake3_hex(b"abc") == "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    t_all = time.perf_counter()

    train, excluded, _, opus_counts = build_training(args)
    y = np.array([r["label"] for r in train])
    classes = np.array(sorted(set(y.tolist())))
    groups = np.array([r["company_group"] for r in train])
    print(f"training: {len(train)} jobs, {len(classes)} classes, {len(set(groups))} companies "
          f"(none={int((y == 'none').sum())})")
    terms = [block_terms(r["title"], r["category"], r["desc"]) for r in train]

    pool = ThreadPoolExecutor(os.cpu_count() or 1)
    print(f"calibration: company-grouped {FOLDS}-fold OOF, vectoriser and quantisation inside each fold")
    T, oof_acc, unreachable, _, _ = calibrate(terms, y, groups, classes, pool)
    print(f"  OOF accuracy {oof_acc:.1%}; T = {T:.4f} by NLL over {len(y) - unreachable} OOF rows "
          f"({unreachable} rows whose class is absent from their fold's training part left out)")

    vec = Vectorizer(terms)
    X = vec.transform(terms)
    W, b, present, unconverged = fit_ovr(X, y, classes, pool)
    q = quantize(W, b, present)
    S = q_scores(q, X)
    train_acc = float((S.argmax(1) == np.searchsorted(classes, y)).mean())
    float_acc = float(((X @ W.T + b).argmax(1) == np.searchsorted(classes, y)).mean())
    nnz = int(np.count_nonzero(q["Wq"]))
    print(f"final: {vec.n_features} features ({', '.join(f'{n} {s}' for (n, *_), s in zip(BLOCKS, vec.sizes))}), "
          f"{unconverged} unconverged, nnz {nnz} of {q['Wq'].size} ({nnz / q['Wq'].size:.1%}), "
          f"train acc float {float_acc:.1%} / quantised {train_acc:.1%}")

    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    blob = serialize(args.model_id, T, classes.tolist(), vec, q)
    with open(args.out, "wb") as f:
        f.write(blob)
    print(f"wrote {args.out}: {len(blob)} bytes (sha256 {hashlib.sha256(blob).hexdigest()[:16]})")

    check_recs = train + excluded
    S_check = np.vstack([S, q_scores(q, vec.transform([block_terms(r["title"], r["category"], r["desc"]) for r in excluded]))])
    fs = self_check(args.out, args.model_id, T, classes, vec, q, check_recs, S_check)
    if args.parity_out:
        parity_fixture(args.parity_out, args.out, fs, train)
    if args.eval_fresh:
        eval_fresh(fs, excluded, opus_counts)
    print(f"\ndone in {time.perf_counter() - t_all:.1f}s")


if __name__ == "__main__":
    main()
