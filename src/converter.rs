use once_cell::sync::Lazy;
use regex::Regex;

static RE_DATA_URI: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"!\[[^\]]*\]\(data:image[^)]*\)").unwrap());
static RE_BLANK_LINES: Lazy<Regex> = Lazy::new(|| Regex::new(r"\n{3,}").unwrap());

pub fn html_to_markdown(html: &str) -> String {
    let md = html2md::parse_html(html);
    clean(&md)
}

fn clean(text: &str) -> String {
    let text = RE_DATA_URI.replace_all(text, "");
    let text = RE_BLANK_LINES.replace_all(&text, "\n\n");

    let trimmed = text
        .lines()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n");

    trimmed.trim_start_matches('\n').to_string()
}
