/// Cuts a mail body down to what the sender wrote new: quoted history, forwarded headers and
/// the signature go.
pub fn mail_body(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t == "--" || t == "-- \u{a0}" || *line == "-- " {
            break;
        }
        if is_original_marker(t) || starts_attribution(&lines, i) || is_header_block(&lines, i) {
            break;
        }
        if t.starts_with('>') || is_mobile_signature(t) {
            continue;
        }
        out.push(line);
    }
    collapse_blank_lines(&out)
}

fn is_original_marker(t: &str) -> bool {
    let t = t.trim_matches(|c: char| c == '-' || c == '_' || c == ' ');
    let lower = t.to_lowercase();
    lower == "original message" || lower == "forwarded message" || lower == "reply message"
}

/// "On Mon, 3 Nov 2026, Ann <a@b.c> wrote:", also when the line is cut in two.
fn starts_attribution(lines: &[&str], i: usize) -> bool {
    let t = lines[i].trim();
    if !["On ", "Le ", "Am ", "El "]
        .iter()
        .any(|p| t.starts_with(p))
    {
        return false;
    }
    let joined = match lines.get(i + 1) {
        Some(next) => format!("{t} {}", next.trim()),
        None => t.to_string(),
    };
    ["wrote:", "a écrit :", "schrieb:", "escribió:"]
        .iter()
        .any(|w| t.ends_with(w) || joined.ends_with(w))
}

/// Outlook's block of "From: ... Sent: ... To: ... Subject: ..." above the quoted mail.
fn is_header_block(lines: &[&str], i: usize) -> bool {
    if !lines[i].trim().to_lowercase().starts_with("from:") {
        return false;
    }
    let next: Vec<String> = lines[i + 1..]
        .iter()
        .take(4)
        .map(|l| l.trim().to_lowercase())
        .collect();
    next.iter()
        .any(|l| l.starts_with("sent:") || l.starts_with("date:"))
        && next
            .iter()
            .any(|l| l.starts_with("to:") || l.starts_with("subject:"))
}

fn is_mobile_signature(t: &str) -> bool {
    let lower = t.to_lowercase();
    lower.starts_with("sent from my ") || lower.starts_with("get outlook for ")
}

fn collapse_blank_lines(lines: &[&str]) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in lines {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.trim().to_string()
}

/// Cuts at a char boundary at or below `max` bytes, marking the cut.
pub fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{} [cut]", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_quoted_lines_and_what_follows_the_attribution() {
        let body = "Sounds good, Friday works.\n\nOn Mon, 2 Nov 2026 at 10:00, Ann <ann@example.com> wrote:\n> Can we meet Friday?\n> Thanks";
        assert_eq!(mail_body(body), "Sounds good, Friday works.");
    }

    #[test]
    fn attribution_split_over_two_lines() {
        let body =
            "Yes.\nOn Mon, 2 Nov 2026 at 10:00, Ann Example\n<ann@example.com> wrote:\n> old";
        assert_eq!(mail_body(body), "Yes.");
    }

    #[test]
    fn drops_the_signature_after_dash_dash() {
        assert_eq!(mail_body("Hi\n\n-- \nAnn Example\nCEO"), "Hi");
    }

    #[test]
    fn drops_original_message_markers() {
        let body =
            "Done.\n\n-----Original Message-----\nFrom: A\nSent: x\nTo: B\nSubject: s\n\nold";
        assert_eq!(mail_body(body), "Done.");
    }

    #[test]
    fn drops_outlook_header_block_without_a_marker() {
        let body = "Thanks!\n\nFrom: Bob\nSent: Monday\nTo: Ann\nSubject: Hi\n\nolder text";
        assert_eq!(mail_body(body), "Thanks!");
    }

    #[test]
    fn a_line_starting_with_from_in_the_body_stays() {
        let body = "From: the look of it, we are done.\nSecond line.";
        assert_eq!(mail_body(body), body);
    }

    #[test]
    fn drops_mobile_signatures_and_extra_blank_lines() {
        assert_eq!(mail_body("A\n\n\n\nB\nSent from my iPhone"), "A\n\nB");
    }

    #[test]
    fn quoted_reply_in_the_middle_loses_only_quoted_lines() {
        assert_eq!(
            mail_body("Re your note:\n> a\nMy answer."),
            "Re your note:\nMy answer."
        );
    }

    #[test]
    fn cut_respects_char_boundaries() {
        let s = "aé".repeat(10);
        let c = cut(&s, 4);
        assert!(c.ends_with("[cut]"));
        assert!(c.starts_with("aéa"));
        assert_eq!(cut("short", 100), "short");
    }
}
