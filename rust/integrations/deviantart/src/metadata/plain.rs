use super::*;

enum Part {
    Text(String),
    Boundary(usize),
}

fn join(parts: &[Part]) -> String {
    let mut text = String::new();
    let mut pending = 0;
    for part in parts {
        match part {
            Part::Boundary(n) => pending = pending.max(*n),
            Part::Text(value) if !value.is_empty() => {
                if pending != 0 && !text.is_empty() {
                    let present = text
                        .bytes()
                        .rev()
                        .take(pending)
                        .take_while(|c| *c == b'\n')
                        .count();
                    text.extend(std::iter::repeat_n('\n', pending - present));
                }
                pending = 0;
                text.push_str(value);
            }
            Part::Text(_) => (),
        }
    }
    text
}

fn parts(n: Entry<'_>, out: &mut Vec<Part>) {
    if let Some(text) = n.value().as_text() {
        out.push(Part::Text(text.to_string()));
        return;
    }
    let Some(el) = n.value().as_element() else {
        return;
    };
    let tag = el.name();
    if tag == "br" {
        out.push(Part::Text("\n".into()));
        return;
    }
    if tag == "hr" {
        out.push(Part::Boundary(2));
        return;
    }
    if tag == "img" {
        let alt = el.attr("alt").unwrap_or("");
        let src = link(el.attr("src").unwrap_or(""));
        out.push(Part::Text(alt.to_owned()));
        if !src.is_empty() {
            out.push(Part::Text(if trim(alt).is_empty() {
                src
            } else {
                format!(" ({src})")
            }));
        }
        return;
    }
    let gap = if tag == "li" { 1 } else { 2 };
    if block(tag) {
        out.push(Part::Boundary(gap));
    }
    let start = out.len();
    for c in n.children() {
        parts(c, out);
    }
    if tag == "a" {
        let href = link(el.attr("href").unwrap_or(""));
        let label = join(&out[start..]);
        if !href.is_empty() && !trim(&label).is_empty() && link(trim(&label)) != href {
            out.push(Part::Text(format!(" ({href})")));
        }
    }
    if block(tag) {
        out.push(Part::Boundary(gap));
    }
}

/// Text-only transports retain visible link destinations and line breaks.
pub fn plain_text(raw: &str) -> Result<String, Error> {
    let html = description(raw)?;
    let (tree, _) = parse(&html)?;
    let mut out = Vec::new();
    for n in tree.root_element().children() {
        parts(n, &mut out);
    }
    Ok(trim(&join(&out).replace("\r\n", "\n").replace('\r', "\n")).to_owned())
}

/// Escaped text for the artist_comments field. This does not send it.
pub fn submission(raw: &str) -> Result<String, Error> {
    Ok(escape(&plain_text(raw)?))
}

pub fn plain_html(raw: &str) -> Result<String, Error> {
    let text = submission(raw)?;
    if text.is_empty() {
        Ok(text)
    } else {
        Ok(format!("<p>{}</p>", text.replace('\n', "<br>")))
    }
}
