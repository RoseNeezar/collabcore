// Email threads from dropped or picked files: a plain parser turns an .eml or .txt thread into messages, newest first.
// The top message is the new text; each "On <date>, <name> wrote:" block and each forwarded block below it is an older
// message of the same thread. Attachments of the file stay with the top message. A .pdf file is one message whose only
// content is the PDF itself.
use base64::Engine;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct EmailMsg {
    /// The Message-ID without angle brackets; quoted messages get `<top id>#q<n>`.
    pub id: String,
    pub message_id: String,
    pub from: String,
    pub at: String,
    pub subject: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub attachments: Vec<Attachment>,
}

/// Reads one email file (.eml, .txt or .pdf) into its messages, newest first.
pub fn parse_file(path: &Path) -> Result<Vec<EmailMsg>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("email").to_string();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => {
            let at = std::fs::metadata(path).and_then(|m| m.modified()).map(|t| iso(chrono::DateTime::<chrono::Utc>::from(t))).unwrap_or_default();
            let id = format!("pdf-{}", &crate::store::sha256_hex(&bytes)[..24]);
            Ok(vec![EmailMsg {
                id: id.clone(),
                message_id: id,
                from: String::new(),
                at,
                subject: name.clone(),
                text: String::new(),
                reply_to: None,
                attachments: vec![Attachment { name, mime: "application/pdf".into(), bytes }],
            }])
        }
        "eml" | "txt" => Ok(parse_thread(&String::from_utf8_lossy(&bytes), &bytes)),
        _ => Err("Add an email as an .eml, .txt or .pdf file".into()),
    }
}

fn iso(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Header block and body of a message or MIME part. Headers are unfolded; names are lower case.
fn split_part(raw: &str) -> (Vec<(String, String)>, String) {
    let norm = raw.replace("\r\n", "\n");
    let (head, body) = match norm.find("\n\n") {
        Some(i) => (norm[..i].to_string(), norm[i + 2..].to_string()),
        None => (norm.clone(), String::new()),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in head.lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !headers.is_empty() {
            let last = headers.last_mut().unwrap();
            last.1.push(' ');
            last.1.push_str(line.trim());
        } else if let Some((k, v)) = line.split_once(':') {
            if !k.contains(' ') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
    }
    (headers, body)
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn param(value: &str, key: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim().eq_ignore_ascii_case(key)).then(|| v.trim().trim_matches('"').to_string())
    })
}

fn decode_qp(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            if i + 1 < b.len() && b[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < b.len() {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn decode_body(body: &str, encoding: &str) -> Vec<u8> {
    match encoding.to_ascii_lowercase().as_str() {
        "base64" => {
            let clean: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            base64::engine::general_purpose::STANDARD.decode(clean.as_bytes()).unwrap_or_default()
        }
        "quoted-printable" => decode_qp(body),
        _ => body.as_bytes().to_vec(),
    }
}

fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in s.replace("<br>", "\n").replace("<br/>", "\n").replace("</p>", "\n").replace("</div>", "\n").chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")
}

/// Walks the MIME tree: the first text/plain part is the body (text/html when there is none); other parts with a
/// file name or a non-text type are attachments.
fn walk(raw: &str, text: &mut Option<String>, html: &mut Option<String>, atts: &mut Vec<Attachment>) {
    let (h, body) = split_part(raw);
    let ctype = header(&h, "content-type").unwrap_or("text/plain").to_string();
    let mime = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if mime.starts_with("multipart/") {
        let Some(boundary) = param(&ctype, "boundary") else { return };
        let delim = format!("--{boundary}");
        for part in body.split(&delim).skip(1) {
            if part.starts_with("--") {
                break;
            }
            walk(part.trim_start_matches('\n'), text, html, atts);
        }
        return;
    }
    let enc = header(&h, "content-transfer-encoding").unwrap_or("7bit");
    let disp = header(&h, "content-disposition").unwrap_or("");
    let file = param(disp, "filename").or_else(|| param(&ctype, "name"));
    let bytes = decode_body(&body, enc);
    if file.is_none() && mime == "text/plain" && text.is_none() {
        *text = Some(String::from_utf8_lossy(&bytes).to_string());
    } else if file.is_none() && mime == "text/html" && html.is_none() {
        *html = Some(strip_html(&String::from_utf8_lossy(&bytes)));
    } else if file.is_some() || !mime.starts_with("text/") {
        atts.push(Attachment { name: file.unwrap_or_else(|| "attachment".into()), mime, bytes });
    }
}

/// "Name <addr>" gives the name; a bare address stays as it is.
fn person(v: &str) -> String {
    let v = v.trim();
    match v.find('<') {
        Some(i) if i > 0 => v[..i].trim().trim_matches('"').trim().to_string(),
        _ => v.trim_matches(['<', '>']).to_string(),
    }
}

fn bare_id(v: &str) -> String {
    v.split_whitespace().last().unwrap_or("").trim_matches(['<', '>']).to_string()
}

/// RFC 2822 dates, and the "Wed, 9 Dec 2026 at 09:30" form of reply lines (read as UTC).
fn parse_date(s: &str) -> Option<String> {
    let s = s.trim();
    if let Ok(t) = chrono::DateTime::parse_from_rfc2822(s) {
        return Some(iso(t.with_timezone(&chrono::Utc)));
    }
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(iso(t.with_timezone(&chrono::Utc)));
    }
    let plain = s.replace(" at ", " ");
    let plain = plain.split_once(", ").filter(|(d, _)| d.len() <= 9 && d.chars().all(|c| c.is_ascii_alphabetic())).map(|(_, r)| r.to_string()).unwrap_or(plain);
    let plain = match plain.split_once(' ') {
        Some((d, r)) if d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => format!("0{d} {r}"),
        _ => plain,
    };
    for f in ["%d %b %Y %H:%M", "%e %b %Y %H:%M", "%d %B %Y %H:%M", "%b %d, %Y %H:%M", "%d %b %Y %H:%M:%S"] {
        if let Ok(t) = chrono::NaiveDateTime::parse_from_str(plain.trim(), f) {
            return Some(iso(t.and_utc()));
        }
    }
    None
}

/// "On <date>, <name> <addr> wrote:" gives (name, ISO date).
fn reply_line(line: &str) -> Option<(String, String)> {
    let s = line.trim().strip_prefix("On ")?.strip_suffix("wrote:")?.trim().trim_end_matches(',');
    let lt = s.rfind('<').unwrap_or(s.len());
    let comma = s[..lt].rfind(", ")?;
    let name = person(&s[comma + 2..]);
    Some((name, parse_date(&s[..comma]).unwrap_or_default()))
}

struct Block {
    depth: usize,
    from: String,
    at: String,
    subject: String,
    lines: Vec<String>,
}

/// Splits the body into the top message and the older messages it quotes or forwards.
fn split_thread(body: &str, top: Block) -> Vec<Block> {
    let mut blocks = vec![top];
    let mut fwd_head = false;
    // A forwarded block is not quoted with ">": every line after the marker is one level deeper.
    let mut shift = 0;
    for raw in body.replace("\r\n", "\n").lines() {
        let mut depth = shift;
        let mut rest = raw;
        loop {
            let t = rest.trim_start();
            if let Some(r) = t.strip_prefix('>') {
                depth += 1;
                rest = r.strip_prefix(' ').unwrap_or(r);
            } else {
                break;
            }
        }
        let line = rest.trim_end();
        if let Some((from, at)) = reply_line(line) {
            blocks.push(Block { depth: depth + 1, from, at, subject: String::new(), lines: vec![] });
            fwd_head = false;
            continue;
        }
        if line.contains("Forwarded message") || line.trim() == "Begin forwarded message:" {
            blocks.push(Block { depth: depth + 1, from: String::new(), at: String::new(), subject: String::new(), lines: vec![] });
            shift += 1;
            fwd_head = true;
            continue;
        }
        if fwd_head {
            let b = blocks.last_mut().unwrap();
            if let Some(v) = line.strip_prefix("From:") {
                b.from = person(v);
                continue;
            }
            if let Some(v) = line.strip_prefix("Date:") {
                b.at = parse_date(v).unwrap_or_default();
                continue;
            }
            if let Some(v) = line.strip_prefix("Subject:") {
                b.subject = v.trim().to_string();
                continue;
            }
            if line.starts_with("To:") || line.starts_with("Cc:") {
                continue;
            }
            if line.trim().is_empty() && b.lines.is_empty() {
                continue;
            }
            fwd_head = false;
        }
        let target = blocks.iter().rposition(|b| b.depth <= depth).unwrap_or(0);
        blocks[target].lines.push(line.to_string());
    }
    blocks
}

fn clean(lines: &[String]) -> String {
    lines.join("\n").trim().to_string()
}

/// Parses one .eml or .txt thread. A .txt file may start with From:, Date: and Subject: lines.
pub fn parse_thread(raw: &str, bytes: &[u8]) -> Vec<EmailMsg> {
    let has_headers = raw.lines().next().is_some_and(|l| l.split_once(':').is_some_and(|(k, _)| !k.contains(' ') && !k.is_empty()));
    let (h, _) = if has_headers { split_part(raw) } else { (vec![], raw.to_string()) };
    let (mut text, mut html, mut atts) = (None, None, Vec::new());
    if has_headers {
        walk(raw, &mut text, &mut html, &mut atts);
    } else {
        text = Some(raw.to_string());
    }
    let body = text.or(html).unwrap_or_default();
    let top_id = header(&h, "message-id").map(bare_id).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("mail-{}", &crate::store::sha256_hex(bytes)[..24]));
    let top = Block {
        depth: 0,
        from: header(&h, "from").map(person).unwrap_or_default(),
        at: header(&h, "date").and_then(parse_date).unwrap_or_default(),
        subject: header(&h, "subject").unwrap_or("").to_string(),
        lines: vec![],
    };
    let in_reply = header(&h, "in-reply-to").map(bare_id);
    let blocks = split_thread(&body, top);
    let ids: Vec<String> = (0..blocks.len()).map(|i| if i == 0 { top_id.clone() } else { format!("{top_id}#q{i}") }).collect();
    let subject = blocks[0].subject.clone();
    let mut out: Vec<EmailMsg> = blocks
        .iter()
        .enumerate()
        .filter(|(i, b)| *i == 0 || !b.lines.iter().all(|l| l.trim().is_empty()))
        .map(|(i, b)| {
            // The message a block replies to is the next block one level deeper.
            // Some clients put older replies side by side at one level; then the next block at the same level is older.
            let later = |d: usize| blocks.iter().enumerate().skip(i + 1).find(|(_, n)| n.depth == d).map(|(j, _)| ids[j].clone());
            let reply_to = later(b.depth + 1).or_else(|| if i == 0 { in_reply.clone() } else { later(b.depth) });
            EmailMsg {
                id: ids[i].clone(),
                message_id: if i == 0 { top_id.clone() } else { String::new() },
                from: b.from.clone(),
                at: b.at.clone(),
                subject: if b.subject.is_empty() { subject.clone() } else { b.subject.clone() },
                text: clean(&b.lines),
                reply_to,
                attachments: if i == 0 { std::mem::take(&mut atts) } else { vec![] },
            }
        })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
}
