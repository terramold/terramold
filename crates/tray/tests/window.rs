//! The page the workshop window shows while the agent starts.

use terramold_tray::window::waiting_page;

#[test]
fn the_waiting_page_says_the_agent_is_starting_without_loading_anything() {
    let page = waiting_page("Starting the agent…");
    assert!(page.starts_with("<!DOCTYPE html>"));
    assert!(page.contains("Starting the agent…"));
    assert!(page.contains("<svg"), "shows the Terramold mark");
    assert!(!page.contains("http"), "needs no network: {page}");
}

#[test]
fn the_waiting_page_escapes_its_words() {
    let page = waiting_page("<b>&</b>");
    assert!(page.contains("&lt;b&gt;&amp;&lt;/b&gt;"));
    assert!(!page.contains("<b>"));
}
