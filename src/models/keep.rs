//! The model rule of a refresh: an installed agent file keeps its model line.
use super::config::clear_frontmatter_model;

/// `release` carrying the model line (or the lack of one) of the `installed` agent file, so refreshing a file never
/// changes the model chosen for it. A file without frontmatter says nothing about the model.
pub fn keep_model(release: &str, installed: &str) -> String {
    let installed = installed.replace("\r\n", "\n");
    let Some(front) = frontmatter(&installed) else {
        return release.to_string();
    };
    let chosen = front.lines().find(|l| l.starts_with("model:"));
    let shipped = frontmatter(release).and_then(|f| f.lines().find(|l| l.starts_with("model:")));
    match (chosen, shipped) {
        (Some(chosen), Some(shipped)) => release.replacen(shipped, chosen, 1),
        (None, _) => clear_frontmatter_model(release).unwrap_or_else(|| release.to_string()),
        (Some(_), None) => release.to_string(),
    }
}

fn frontmatter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---\n")?;
    rest.find("\n---").map(|end| &rest[..end])
}
