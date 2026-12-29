//! What the workshop window shows before the agent answers.

/// A page with the Terramold mark and `message`, shown until the agent's
/// console answers. It loads nothing, so it works offline.
pub fn waiting_page(message: &str) -> String {
    let message = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"><meta name="color-scheme" content="light dark">
<style>
html,body{{height:100%;margin:0}}
body{{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:16px;
font:15px system-ui,-apple-system,"Segoe UI",sans-serif;color:#6b6a66;background:#fff}}
@media (prefers-color-scheme:dark){{body{{background:#161615;color:#a3a29e}}}}
svg{{animation:breathe 1.6s ease-in-out infinite}}
@keyframes breathe{{50%{{opacity:.45}}}}
</style></head><body>
<svg viewBox="0 0 40 40" width="56" height="56" aria-hidden="true"><path fill="#FF5A1F" d="M6.144 12A16 16 0 0 1 33.856 12Z M4.646 15.5H18.25V35.904A16 16 0 0 1 4.646 15.5Z M21.75 15.5H35.354A16 16 0 0 1 21.75 35.904Z"/></svg>
<p>{message}</p>
</body></html>"##
    )
}
