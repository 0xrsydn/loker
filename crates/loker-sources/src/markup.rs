use std::borrow::Cow;

use loker_core::normalize::decode_entities;

pub fn unwrap_escaped_html(html: &str) -> Cow<'_, str> {
    let escaped_tag = html
        .trim_start()
        .strip_prefix("&lt;")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| c.is_ascii_alphabetic());
    if !escaped_tag {
        return Cow::Borrowed(html);
    }
    let (escaped, tagged) = html.split_at(html.find('<').unwrap_or(html.len()));
    Cow::Owned(decode_entities(escaped) + tagged)
}

pub fn drop_escaped_newlines(html: &str) -> Cow<'_, str> {
    const ESCAPED_NEWLINE: &str = "\\n";
    if !html.contains(ESCAPED_NEWLINE) {
        return Cow::Borrowed(html);
    }
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find(ESCAPED_NEWLINE) {
        let (before, after) = (&rest[..i], &rest[i + ESCAPED_NEWLINE.len()..]);
        out.push_str(before);
        let mut next = after.trim_start();
        while let Some(more) = next.strip_prefix(ESCAPED_NEWLINE) {
            next = more.trim_start();
        }
        let between_tags =
            (out.trim().is_empty() || ends_with_closing_tag(&out)) && next.starts_with('<');
        if !between_tags {
            out.push_str(ESCAPED_NEWLINE);
        }
        rest = after;
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn ends_with_closing_tag(html: &str) -> bool {
    let trimmed = html.trim_end();
    let Some(tag) = trimmed
        .strip_suffix('>')
        .and_then(|t| t.rfind('<').map(|i| &t[i..]))
    else {
        return false;
    };
    tag.starts_with("</") || tag.ends_with('/')
}

pub fn employer_markdown(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut in_fence = false;
    for (n, line) in md.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let line = match line[indent..].strip_prefix("\\- ") {
            Some(item) => Cow::Owned(format!("{}- {item}", &line[..indent])),
            None => Cow::Borrowed(line),
        };
        out.push_str(&strong_pairs(&line));
    }
    out
}

struct StarRun {
    start: usize,
    end: usize,
    stars: usize,
}

fn star_runs(line: &str) -> Vec<StarRun> {
    let mut runs = Vec::new();
    let mut i = 0;
    while let Some(found) = line[i..].find("\\*") {
        let start = i + found;
        let mut end = start;
        while line[end..].starts_with("\\*") {
            end += 2;
        }
        runs.push(StarRun {
            start,
            end,
            stars: (end - start) / 2,
        });
        i = end;
    }
    runs
}

fn strong_pairs(line: &str) -> Cow<'_, str> {
    let runs = star_runs(line);
    let before = |r: &StarRun| line[..r.start].chars().next_back();
    let after = |r: &StarRun| line[r.end..].chars().next();
    let opens = |r: &StarRun| {
        matches!(r.stars, 2 | 3)
            && after(r).is_some_and(|c| !c.is_whitespace())
            && before(r).is_none_or(|c| c.is_whitespace() || "([{\"'“‘*_".contains(c))
    };
    let closes = |r: &StarRun| {
        matches!(r.stars, 2 | 3)
            && before(r).is_some_and(|c| !c.is_whitespace())
            && after(r).is_none_or(|c| c.is_whitespace() || ".,;:!?)]}\"'”’*_-".contains(c))
    };
    let mut pairs = Vec::new();
    let mut k = 0;
    while k + 1 < runs.len() {
        let (open, close) = (&runs[k], &runs[k + 1]);
        if opens(open) && closes(close) && open.stars == close.stars {
            pairs.push((open, close));
            k += 2;
        } else {
            k += 1;
        }
    }
    if pairs.is_empty() {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for run in pairs.iter().flat_map(|(o, c)| [o, c]) {
        out.push_str(&line[at..run.start]);
        out.push_str(&"*".repeat(run.stars));
        at = run.end;
    }
    out.push_str(&line[at..]);
    Cow::Owned(out)
}

pub fn utf8_read_as_latin1(s: &str) -> Cow<'_, str> {
    if s.chars().all(|c| (c as u32) < 0xC2 || (c as u32) > 0xF4) {
        return Cow::Borrowed(s);
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let lead = chars[i] as u32;
        let continuation = match lead {
            0xC2..=0xDF => 1,
            0xE0..=0xEF => 2,
            0xF0..=0xF4 => 3,
            _ => 0,
        };
        let tail = chars.get(i + 1..i + 1 + continuation).unwrap_or_default();
        let bytes: Vec<u8> = std::iter::once(lead)
            .chain(tail.iter().map(|&c| c as u32))
            .filter_map(|b| u8::try_from(b).ok())
            .collect();
        let repaired = (continuation > 0
            && tail.len() == continuation
            && bytes.len() == continuation + 1
            && tail.iter().all(|&c| (0x80..=0xBF).contains(&(c as u32))))
        .then(|| std::str::from_utf8(&bytes).ok())
        .flatten();
        match repaired {
            Some(text) => {
                out.push_str(text);
                i += continuation + 1;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_typed_into_html_reads_as_markdown() {
        let cases = [
            (
                "Please mention the word \\*\\*AMAZEMENT\\*\\* and tag RMTAzLjIz when applying",
                "Please mention the word **AMAZEMENT** and tag RMTAzLjIz when applying",
            ),
            (
                "\\*\\*\\*Note: We currently don't hire in California or New York metro\\*\\*\\*",
                "***Note: We currently don't hire in California or New York metro***",
            ),
            (
                "*\\*\\*This job description is not a contractual document.\\*\\**",
                "***This job description is not a contractual document.***",
            ),
            (
                "*   **\\*\\*This is an independent contractor position.\\*\\***",
                "*   ****This is an independent contractor position.****",
            ),
            (
                "\\- Bring structure and clear ownership to how data is organized",
                "- Bring structure and clear ownership to how data is organized",
            ),
            (
                "  \\- Native **Arabic (Jordan)** speaker;",
                "  - Native **Arabic (Jordan)** speaker;",
            ),
            (
                "Zone 1: *Bay Area* - \\$191,800 - \\$263,670\\*\\*",
                "Zone 1: *Bay Area* - \\$191,800 - \\$263,670\\*\\*",
            ),
            (
                "*   \\[AI, must-have\\] AI call governance\\*\\*: Able to design permission",
                "*   \\[AI, must-have\\] AI call governance\\*\\*: Able to design permission",
            ),
            (
                "\\* Country-specific programs and initiatives may be available.",
                "\\* Country-specific programs and initiatives may be available.",
            ),
            (
                "*\\*Compensation ranges are country specific.*",
                "*\\*Compensation ranges are country specific.*",
            ),
            (
                "salary \\*\\* see the note \\*\\* below",
                "salary \\*\\* see the note \\*\\* below",
            ),
            (
                "\\*\\*Bold that\nruns over a line\\*\\*",
                "\\*\\*Bold that\nruns over a line\\*\\*",
            ),
            (
                "### \\- Frontend and Backend Developer",
                "### \\- Frontend and Backend Developer",
            ),
            ("\\#*LI-REMOTE*", "\\#*LI-REMOTE*"),
            ("**\\_\\_\\_\\_\\_\\_**", "**\\_\\_\\_\\_\\_\\_**"),
            (
                "Team Lead Account Executive (m/w/\\*) mit Erfahrung",
                "Team Lead Account Executive (m/w/\\*) mit Erfahrung",
            ),
            (
                "```\n\\*\\*x\\*\\*\n\\- y\n```",
                "```\n\\*\\*x\\*\\*\n\\- y\n```",
            ),
        ];
        for (md, expected) in cases {
            assert_eq!(employer_markdown(md), expected, "{md}");
        }
    }

    #[test]
    fn escaped_html_is_unwrapped_once() {
        let cases = [
            (
                "&lt;p&gt;&lt;span&gt;At Curtins, we&#39;re hiring.&lt;/span&gt;&lt;/p&gt;<br/><br/>Please mention",
                "<p><span>At Curtins, we're hiring.</span></p><br/><br/>Please mention",
            ),
            (
                "&lt;h3&gt;Marketing Student Assistant&lt;/h3&gt;",
                "<h3>Marketing Student Assistant</h3>",
            ),
            (
                "<p>Write &lt;div&gt; and &lt;span&gt; by hand.</p>",
                "<p>Write &lt;div&gt; and &lt;span&gt; by hand.</p>",
            ),
            ("&lt;3 years of experience", "&lt;3 years of experience"),
            (
                "approximately &lt;XX%&gt; travel",
                "approximately &lt;XX%&gt; travel",
            ),
        ];
        for (html, expected) in cases {
            assert_eq!(unwrap_escaped_html(html), expected, "{html}");
        }
    }

    #[test]
    fn a_literal_backslash_n_between_tags_is_dropped() {
        let cases = [
            ("</ul>\\n<p></p><p><b>", "</ul><p></p><p><b>"),
            ("<p></p>\\n\n\n<p><strong>", "<p></p>\n\n<p><strong>"),
            (
                "a year</div>\\n<br/><br/>Please",
                "a year</div><br/><br/>Please",
            ),
            ("\\n<p></p><p><br></p>", "<p></p><p><br></p>"),
            ("<code>\\n</code>", "<code>\\n</code>"),
            ("<p>split on \\n in Go</p>", "<p>split on \\n in Go</p>"),
            ("</div>\\n and more", "</div>\\n and more"),
        ];
        for (html, expected) in cases {
            assert_eq!(drop_escaped_newlines(html), expected, "{html}");
        }
    }

    #[test]
    fn utf8_read_as_latin1_is_repaired() {
        let cases = [
            ("Weâ\u{80}\u{99}re looking", "We’re looking"),
            (
                "Capmo â\u{80}\u{93} und du sorgst dafÃ¼r",
                "Capmo – und du sorgst dafür",
            ),
            ("time.Â\u{a0}Bounteous", "time.\u{a0}Bounteous"),
            ("About DEUNA\u{a0}ð\u{9f}§¡", "About DEUNA\u{a0}🧡"),
            ("Å\u{8c}URA", "ŌURA"),
            ("café, naïve, Zürich", "café, naïve, Zürich"),
            ("Ã alone", "Ã alone"),
            ("We’re fine", "We’re fine"),
        ];
        for (text, expected) in cases {
            assert_eq!(utf8_read_as_latin1(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_remoteok_description_reads_as_its_author_wrote_it() {
        let html = "&lt;p&gt;Weâ\u{80}\u{99}re hiring.&lt;/p&gt;\\n<br/><br/>Please mention the word **TENDER** when applying";
        let md = crate::html_to_md(Some(&utf8_read_as_latin1(html))).unwrap();
        assert_eq!(
            md.as_deref(),
            Some("We’re hiring.\n\n  \n  \nPlease mention the word **TENDER** when applying")
        );
    }
}
