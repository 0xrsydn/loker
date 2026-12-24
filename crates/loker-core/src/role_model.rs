use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, ensure};

use crate::classify::{self, RoleAnswer};
use crate::model::NewJob;
use crate::role::{self, Role};

pub const DEFAULT_MODEL_BYTES: &[u8] = include_bytes!("../data/role-model-v1.lkrm");

pub const LOCAL_PREFIX: &str = "local/";

pub const LOCAL_MIN_CONFIDENCE: f64 = 0.35;

const MAGIC: &[u8; 4] = b"LKRM";
const FORMAT_VERSION: u32 = 1;
const BLOCKS: usize = 3;
const DESC_CHARS: usize = 1200;
const TOP: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct LocalPrediction {
    pub answer: RoleAnswer,
    pub margin: f64,
}

#[derive(Debug, Clone)]
pub struct LocalRoleModel {
    model_id: String,
    temperature: f32,
    min_margin: f32,
    classes: Vec<String>,
    blocks: [HashMap<String, (u32, f32)>; BLOCKS],
    biases: Vec<f64>,
    by_feature: Vec<Vec<(u16, f64)>>,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> anyhow::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .context("truncated LKRM payload")?;
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn array<const N: usize>(&mut self) -> anyhow::Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("N bytes"))
    }

    fn u8(&mut self) -> anyhow::Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> anyhow::Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> anyhow::Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> anyhow::Result<f32> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    fn string(&mut self) -> anyhow::Result<String> {
        let n = self.u16()? as usize;
        Ok(std::str::from_utf8(self.take(n)?)
            .context("LKRM string is not UTF-8")?
            .to_string())
    }
}

impl LocalRoleModel {
    pub fn bundled() -> &'static Self {
        static MODEL: OnceLock<LocalRoleModel> = OnceLock::new();
        MODEL.get_or_init(|| {
            LocalRoleModel::from_bytes(DEFAULT_MODEL_BYTES).expect("the bundled role model parses")
        })
    }

    pub fn load(path: Option<&Path>) -> anyhow::Result<Cow<'static, Self>> {
        Ok(match path {
            Some(p) => Cow::Owned(Self::from_path(p)?),
            None => Cow::Borrowed(Self::bundled()),
        })
    }

    pub fn from_path(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_bytes(&bytes).with_context(|| format!("loading {}", path.display()))
    }

    pub fn from_bytes(compressed: &[u8]) -> anyhow::Result<Self> {
        let mut payload = Vec::new();
        flate2::read::ZlibDecoder::new(compressed)
            .read_to_end(&mut payload)
            .context("LKRM is not zlib data")?;
        let mut r = Reader {
            data: &payload,
            pos: 0,
        };
        ensure!(r.take(4)? == MAGIC, "not an LKRM model (bad magic)");
        let format = r.u32()?;
        ensure!(
            format == FORMAT_VERSION,
            "LKRM format {format} is not supported (this loker reads {FORMAT_VERSION})"
        );
        let vocab = r.u32()?;
        ensure!(
            vocab == role::VERSION,
            "the model is for role vocabulary {vocab}, this loker has {}",
            role::VERSION
        );
        let model_id = r.string()?;
        ensure!(
            model_id.starts_with(LOCAL_PREFIX),
            "model id `{model_id}` does not start with `{LOCAL_PREFIX}`"
        );
        let temperature = r.f32()?;
        let min_margin = r.f32()?;
        ensure!(
            temperature.is_finite() && temperature > 0.0,
            "temperature {temperature} is not a positive number"
        );
        let n_classes = r.u16()? as usize;
        ensure!(n_classes > 0, "the model has no classes");
        let classes = (0..n_classes)
            .map(|_| {
                let c = r.string()?;
                let known = c == "none"
                    || serde_json::from_value::<Role>(serde_json::Value::String(c.clone())).is_ok();
                ensure!(known, "class `{c}` is not a role");
                Ok(c)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let n_blocks = r.u8()? as usize;
        ensure!(
            n_blocks == BLOCKS,
            "{n_blocks} feature blocks, expected {BLOCKS}"
        );
        let mut blocks: [HashMap<String, (u32, f32)>; BLOCKS] = Default::default();
        let mut total: u32 = 0;
        for block in &mut blocks {
            let n = r.u32()?;
            let tokens = (0..n)
                .map(|_| r.string())
                .collect::<anyhow::Result<Vec<_>>>()?;
            for (i, token) in tokens.into_iter().enumerate() {
                let idf = r.f32()?;
                let global = total.checked_add(i as u32).context("too many features")?;
                ensure!(
                    block.insert(token, (global, idf)).is_none(),
                    "a token is listed twice in one block"
                );
            }
            total = total.checked_add(n).context("too many features")?;
        }
        let biases = (0..n_classes)
            .map(|_| r.f32().map(f64::from))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let scales = (0..n_classes)
            .map(|_| r.f32().map(f64::from))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut by_feature: Vec<Vec<(u16, f64)>> = vec![Vec::new(); total as usize];
        for (class, scale) in scales.iter().enumerate() {
            let nnz = r.u32()? as usize;
            let indices = r.take(nnz.checked_mul(2).context("too many weights")?)?;
            let weights = r.take(nnz)?;
            let (pairs, _) = indices.as_chunks::<2>();
            for (pair, &w) in pairs.iter().zip(weights) {
                let idx = u16::from_le_bytes(*pair) as usize;
                ensure!(
                    idx < by_feature.len(),
                    "feature index {idx} is out of range ({} features)",
                    by_feature.len()
                );
                by_feature[idx].push((class as u16, f64::from(w as i8) * scale));
            }
        }
        ensure!(
            r.pos == payload.len(),
            "{} trailing bytes after the model",
            payload.len() - r.pos
        );
        Ok(LocalRoleModel {
            model_id,
            temperature,
            min_margin,
            classes,
            blocks,
            biases,
            by_feature,
        })
    }

    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn min_margin(&self) -> f32 {
        self.min_margin
    }

    pub fn predict(&self, job: &NewJob) -> LocalPrediction {
        self.predict_text(
            &job.title,
            job.category.as_deref().unwrap_or(""),
            job.description_md.as_deref().unwrap_or(""),
        )
    }

    fn predict_text(&self, title: &str, category: &str, description: &str) -> LocalPrediction {
        let doc = format!(
            "{title}\n{category}\n{}",
            classify::collapsed_prefix(description, DESC_CHARS)
        );
        let title_words = ascii_words(title);
        let mut char_grams = Vec::new();
        for w in &title_words {
            let padded = format!(" {w} ");
            for n in 2..=5 {
                char_grams.extend(
                    padded
                        .as_bytes()
                        .windows(n)
                        .map(|g| std::str::from_utf8(g).expect("ASCII").to_string()),
                );
            }
        }
        let terms = [
            word_ngrams(&ascii_words(&doc), 2),
            word_ngrams(&ascii_words(&format!("{title} {category}")), 3),
            char_grams,
        ];
        let mut scores = self.biases.clone();
        for (block, tokens) in self.blocks.iter().zip(&terms) {
            let mut seen: HashMap<u32, (u32, f32)> = HashMap::new();
            for t in tokens {
                if let Some(&(idx, idf)) = block.get(t.as_str()) {
                    seen.entry(idx).or_insert((0, idf)).0 += 1;
                }
            }
            let mut values: Vec<(u32, f64)> = seen
                .into_iter()
                .map(|(idx, (count, idf))| (idx, (1.0 + f64::from(count).ln()) * f64::from(idf)))
                .collect();
            values.sort_unstable_by_key(|&(idx, _)| idx);
            let norm = values.iter().map(|(_, v)| v * v).sum::<f64>().sqrt();
            for (idx, v) in values {
                let v = if norm > 0.0 { v / norm } else { v };
                for &(class, w) in &self.by_feature[idx as usize] {
                    scores[class as usize] += v * w;
                }
            }
        }
        let mut best = 0;
        for (i, s) in scores.iter().enumerate() {
            if *s > scores[best] {
                best = i;
            }
        }
        let margin = scores[best];
        let t = f64::from(self.temperature);
        let exps: Vec<f64> = scores.iter().map(|s| ((s - margin) * t).exp()).collect();
        let sum: f64 = exps.iter().sum();
        let probs: Vec<f64> = exps.iter().map(|e| e / sum).collect();
        let mut order: Vec<usize> = (0..probs.len()).collect();
        order.sort_by(|&a, &b| probs[b].total_cmp(&probs[a]).then(a.cmp(&b)));
        let top = order
            .iter()
            .take(TOP)
            .map(|&i| (self.classes[i].clone(), probs[i]))
            .collect();
        LocalPrediction {
            answer: RoleAnswer {
                model: self.model_id.clone(),
                choice: self.classes[best].clone(),
                confidence: probs[best],
                top,
            },
            margin,
        }
    }
}

fn ascii_words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(str::to_string)
        .collect()
}

fn word_ngrams(words: &[String], max: usize) -> Vec<String> {
    (1..=max)
        .flat_map(|n| words.windows(n).map(|w| w.join(" ")))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{DEFAULT_MODEL_BYTES, LOCAL_MIN_CONFIDENCE, LocalRoleModel};
    use crate::model::{Eligibility, Method, NewJob};

    struct Parity {
        title: &'static str,
        category: &'static str,
        description: &'static str,
        choice: &'static str,
        confidence: f64,
        margin: f64,
        top: [(&'static str, f64); 3],
    }

    const PARITY: [Parity; 5] = [
        Parity {
            title: "AI/ML Engineer",
            category: "Engineering",
            description: "### About the Role Join an early-stage, venture-backed AI startup reimagining computer-aided engineering (CAE) for the AI era. As an AI/ML Engineer, you'll shape the future of engineering automation by building AI that thinks like an engineer — designing, training, and deploying models that accelerate simulation, improve accuracy, and unlock entirely new ways of exploring the design space. From adaptive solvers and reduced-order modeling to generative design and real-time validation, your work will push the boundaries of what CAE can achieve. You'll collaborate closely with experts in applied AI and mechanical engineering, integrating machine learning directly into high-fidelity simulation pipelines to help customers iterate faster, diagnose failures earlier, and bring better products to market. This is a rare opportunity to join early and make a foundational impact. ### What You'll Do * Research, design, and develop AI/ML algorithms to tackle complex challenges in simulation, design automation, and computer-aided engineering. * Build scalable AI solutions and collaborate with cross-functional teams to integrate models seamlessly into existing CAE workflows and infrastructure. * Le",
            choice: "ml_engineering",
            confidence: 0.9299708607186382,
            margin: 0.1651578774398077,
            top: [
                ("ml_engineering", 0.9299708607186382),
                ("ml_infrastructure", 0.015240684299820445),
                ("ai_engineering", 0.014621182112109265),
            ],
        },
        Parity {
            title: "Software Engineer",
            category: "",
            description: "Remote - Mirantis, an IREN company, is the Kubernetes-native AI infrastructure company, enabling organizations to build and operate scalable, secure, and sovereign infrastructure for modern AI, machine learning, and data-intensive applications. By combining open source innovatio... Please mention the word \\*\\*SEAMLESS\\*\\* and tag RMTAzLjIzMC44MS40Nw== when applying to show you read the job post completely (#RMTAzLjIzMC44MS40Nw==). This is a beta feature to avoid spam applicants. Companies can search these words to find applicants that read this and see they're human.",
            choice: "software",
            confidence: 0.9965103917577194,
            margin: 0.6415714164014699,
            top: [
                ("software", 0.9965103917577194),
                ("sales_engineering", 0.0003525919451636288),
                ("infrastructure", 0.0003223509365138412),
            ],
        },
        Parity {
            title: "Member of Technical Staff, Mercor Enterprise Platform",
            category: "Engineering; Core Engineering",
            description: "# **About Mercor** Mercor’s mission is to organize human intelligence for the AI economy. We build the infrastructure that enables frontier AI labs and enterprises to train, evaluate, and improve AI on real-world professional work. More than five million experts have joined our network, and we pay out over \\$5 million daily for their knowledge and expertise. We built our training and evaluation infrastructure alongside the world’s leading AI labs. Now, we’re bringing those capabilities to enterprises across industries, enabling them to train, evaluate, and improve AI using their own expertise and standards. Our APEX benchmarks measure how AI performs on economically valuable work, while our enterprise evaluations and post-training capabilities turn those insights into measurable improvements across real-world workflows. Our work sits at the intersection of frontier AI, human expertise, and real-world application. We’re solving problems few companies have encountered, with the opportunity to influence what the world’s most advanced AI systems become capable of doing. We’re looking for people who bring different perspectives, take ownership, exercise sound judgment, and hold themselv",
            choice: "software",
            confidence: 0.24994141328901057,
            margin: -0.47967124256314453,
            top: [
                ("software", 0.24994141328901057),
                ("ai_engineering", 0.07358274445566483),
                ("engineering_management", 0.0368723507130181),
            ],
        },
        Parity {
            title: "Account Executive – Business Development Sales, Healthcare SaaS",
            category: "Sales and Marketing",
            description: "**Headquarters:** United States, UNITED STATES, United States ### Company Description Experian is a global data and technology company, powering opportunities for people and businesses around the world. We operate across a range of markets, from financial services to healthcare, automotive, agribusiness, insurance, and many more. Experian invests in people and new advanced technologies to unlock the power of data. We have an amazing team of 25,200 people in 32 countries. ### Job Description **This is a remote, enterprise healthcare sales role with up to 50% travel, within the U.S.** As a Business Development Sales professional, you will focus on developing executive-level relationships within specialty market segments across national healthcare organizations, technology partners, and business process organizations (BPOs). · Lead the complete enterprise sales lifecycle including territory planning, pipeline development, outbound prospecting, executive discovery, solution demonstrations, proposal development, contract negotiation, procurement navigation, and close · Develop executive-level relationships with CFOs, CIOs, CROs, COOs, revenue cycle leaders, patient access executives, di",
            choice: "sales",
            confidence: 0.9999999462795788,
            margin: 2.504809409362795,
            top: [
                ("sales", 0.9999999462795788),
                ("healthcare", 2.888087152139568e-09),
                ("admin", 2.3672504322524473e-09),
            ],
        },
        Parity {
            title: "Sr. Staff Software Engineer, Notifications & Growth Platform",
            category: "Full-Stack Programming",
            description: "**Headquarters:** San Francisco, CA, US; Remote, US **About Pinterest:** Millions of people around the world come to our platform to find creative ideas, dream about new possibilities and plan for memories that will last a lifetime. At Pinterest, we’re on a mission to bring everyone the inspiration to create a life they love, and that starts with the people behind the product. Discover a career where you ignite innovation for millions, transform passion into growth opportunities, celebrate each other’s unique experiences and embrace the [flexibility](https://www.pinterestcareers.com/our-life/pinflex/) to do your best work. Creating a career you love? It’s Possible. At Pinterest, AI isn't just a feature, it's a powerful partner that augments our creativity and amplifies our impact, and we’re looking for candidates who are excited to be a part of that. To get a complete picture of your experience and abilities, we’ll explore your foundational skills and how you collaborate with AI. Through our interview process, what matters most is that you can always explain your approach, showing us not just what you know, but how you think. You can read more about our AI interview philosophy and ",
            choice: "product_engineer",
            confidence: 0.13480097114227874,
            margin: -0.6273462628647367,
            top: [
                ("product_engineer", 0.13480097114227874),
                ("ml_infrastructure", 0.05764465120866327),
                ("infrastructure", 0.05105339177571022),
            ],
        },
    ];

    #[test]
    fn scores_match_the_python_trainer() {
        let model = LocalRoleModel::bundled();
        assert_eq!(model.model_id(), "local/tfidf-v1");
        for case in &PARITY {
            let got = model.predict_text(case.title, case.category, case.description);
            let a = &got.answer;
            assert_eq!(a.choice, case.choice, "{}", case.title);
            assert!(
                (a.confidence - case.confidence).abs() < 1e-5,
                "{}: {} vs {}",
                case.title,
                a.confidence,
                case.confidence
            );
            assert!(
                (got.margin - case.margin).abs() < 1e-5,
                "{}: margin {} vs {}",
                case.title,
                got.margin,
                case.margin
            );
            assert_eq!(a.top.len(), 3);
            for ((class, p), (want, q)) in a.top.iter().zip(case.top) {
                assert_eq!(class, want, "{}", case.title);
                assert!((p - q).abs() < 1e-5, "{}: {class} {p} vs {q}", case.title);
            }
        }
    }

    #[test]
    fn a_damaged_or_foreign_model_is_refused() {
        let payload = {
            let mut out = Vec::new();
            std::io::Read::read_to_end(
                &mut flate2::read::ZlibDecoder::new(DEFAULT_MODEL_BYTES),
                &mut out,
            )
            .unwrap();
            out
        };
        let pack = |bytes: &[u8]| {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(bytes).unwrap();
            z.finish().unwrap()
        };
        assert!(LocalRoleModel::from_bytes(&pack(&payload)).is_ok());
        let with = |at: usize, value: &[u8]| {
            let mut p = payload.clone();
            p[at..at + value.len()].copy_from_slice(value);
            pack(&p)
        };
        let extended = [payload.as_slice(), &[0]].concat();
        let bad = [
            ("empty", Vec::new()),
            ("not zlib", payload.clone()),
            (
                "truncated stream",
                DEFAULT_MODEL_BYTES[..DEFAULT_MODEL_BYTES.len() / 2].to_vec(),
            ),
            ("truncated payload", pack(&payload[..payload.len() - 1])),
            ("trailing byte", pack(&extended)),
            ("magic", with(0, b"XKRM")),
            ("format", with(4, &2u32.to_le_bytes())),
            ("vocabulary", with(8, &99u32.to_le_bytes())),
        ];
        for (what, bytes) in bad {
            assert!(LocalRoleModel::from_bytes(&bytes).is_err(), "{what}");
        }
    }

    #[test]
    fn a_job_outside_the_training_data_is_unsure() {
        let model = LocalRoleModel::bundled();
        for title in ["CDL Class A Truck Driver", "Barista"] {
            let job = NewJob {
                source_id: "test".into(),
                source_job_id: title.into(),
                source_url: String::new(),
                canonical_url: String::new(),
                apply_url: None,
                title: title.into(),
                company: "Co".into(),
                company_logo: None,
                seniority: None,
                employment_type: None,
                category: None,
                eligibility: Eligibility::unknown(Method::Rules),
                pay: None,
                tech_tags: Vec::new(),
                description_md: Some(format!("{title} wanted for our location.")),
                posted_at: None,
                expires_at: None,
                visa: None,
                experience: None,
                raw: serde_json::Value::Null,
            };
            let a = model.predict(&job).answer;
            assert!(
                a.confidence < LOCAL_MIN_CONFIDENCE,
                "{title}: {} ({})",
                a.choice,
                a.confidence
            );
            assert_eq!(
                crate::classify::classify_with(&job, Some(&a)),
                None,
                "{title}"
            );
        }
    }
}
