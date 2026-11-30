use std::collections::HashMap;
use std::sync::Arc;

use super::{clean, to_text, Cleaned, Mode};

fn email(html: &str) -> Cleaned {
    clean(html, Mode::Email, Arc::default())
}

fn fragment(html: &str) -> Cleaned {
    clean(html, Mode::Fragment, Arc::default())
}

/// Both modes, for what no mode may let through.
fn both(html: &str) -> [Cleaned; 2] {
    [email(html), fragment(html)]
}

#[test]
fn scripts_and_event_handlers_go() {
    for c in both(
        "<p onclick=\"x()\" onmouseover=x>hi</p><script>alert(1)</script>\
         <img src=\"data:image/gif;base64,R0lGOD\" onerror=\"x()\"><a href=\"http://a.example/\" onfocus=x>l</a>",
    ) {
        for bad in ["script", "alert", "onclick", "onerror", "onmouseover", "onfocus"] {
            assert!(!c.html.contains(bad), "{bad} in {}", c.html);
        }
        assert!(c.html.contains("hi"));
    }
}

#[test]
fn only_web_mail_and_phone_links_stay() {
    for href in [
        "javascript:alert(1)",
        " JaVa\tScRiPt:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "cid:abc",
        "file:///c:/windows/system32/calc.exe",
        "ms-msdt:id",
        "/relative",
        "#x",
    ] {
        for c in both(&format!("<a href=\"{href}\">x</a>")) {
            assert!(!c.html.contains("href"), "{href}: {}", c.html);
            assert!(c.links.is_empty(), "{href}");
        }
    }
    let c = email("<a href=\"https://a.example/p?q=1&amp;r=2\">a</a><a href=\"mailto:x@y.example\">m</a><a href=\"tel:+15551234\">t</a>");
    let urls: Vec<_> = c.links.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://a.example/p?q=1&r=2",
            "mailto:x@y.example",
            "tel:+15551234"
        ]
    );
    // The list shows what the browser opens: tabs and breaks gone, backslashes as slashes, the
    // host in punycode.
    let c = email(
        "<a href=\"https://www.bank.example\t.evil.example/\">a</a>\
         <a href=\"https:\\\\a.example\\p\">b</a>\
         <a href=\"https://b\u{430}nk.example/\">c</a>",
    );
    let urls: Vec<_> = c.links.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://www.bank.example.evil.example/",
            "https://a.example/p",
            "https://xn--bnk-6cd.example/"
        ]
    );
    for l in &c.links {
        assert!(
            c.html.contains(&format!("href=\"{}\"", l.url)),
            "{}",
            c.html
        );
    }
}

#[test]
fn links_are_opened_in_no_new_window() {
    let c =
        email("<a href=\"https://a.example/\" target=\"_blank\" ping=\"https://t.example/\">a</a>");
    assert!(!c.html.contains("target"));
    assert!(!c.html.contains("ping"));
    assert!(c.html.contains("noreferrer"));
}

#[test]
fn the_link_list_shows_the_real_address_and_the_shown_text() {
    let c = email(
        "<a href=\"http://evil.example/login\"> https://bank.example\n <b>sign in</b></a>\
         <a title='<a href=\"http://fake.example/\">'>no link</a>\
         <a href=\"http://evil.example/login\"> https://bank.example sign in</a>",
    );
    assert_eq!(c.links.len(), 1, "{:?}", c.links);
    assert_eq!(c.links[0].url, "http://evil.example/login");
    assert_eq!(c.links[0].text, "https://bank.example sign in");
}

#[test]
fn forms_objects_documents_and_redirects_go() {
    for c in both(
        "<base href=\"http://x.example/\"><meta http-equiv=\"refresh\" content=\"0;url=http://x.example/\">\
         <link rel=\"stylesheet\" href=\"http://x.example/a.css\"><form action=\"http://x.example/\"><input name=a><button>b</button></form>\
         <object data=\"http://x.example/a.swf\"></object><embed src=\"http://x.example/a.swf\"><iframe src=\"http://x.example/\"></iframe>\
         <video src=\"http://x.example/v\" poster=\"http://x.example/p\"></video><audio src=\"http://x.example/a\"></audio>text",
    ) {
        for bad in [
            "<base", "<meta", "refresh", "<link", "<form", "<input", "<button", "<object", "<embed", "<iframe", "<video", "<audio",
            "x.example",
        ] {
            assert!(!c.html.contains(bad), "{bad} in {}", c.html);
        }
        assert!(c.html.contains("text"));
    }
}

#[test]
fn svg_images_and_uses_go() {
    for c in both(
        "<svg width=\"10\"><image href=\"http://x.example/a.png\"/><use href=\"http://x.example/a.svg#b\"/>\
         <a href=\"javascript:alert(1)\"><text>t</text></a></svg><math><mi xlink:href=\"javascript:alert(1)\">x</mi></math>",
    ) {
        for bad in ["<svg", "<image", "<use", "<math", "x.example", "javascript"] {
            assert!(!c.html.contains(bad), "{bad} in {}", c.html);
        }
    }
}

#[test]
fn a_style_element_in_foreign_content_cannot_open_the_page() {
    for c in both("<svg><style><a title=\"</style><img src=x onerror=alert(1)>\">t</a></style></svg><math><style><img src=x onerror=alert(2)></style></math>") {
        assert!(!c.html.contains("onerror"), "{}", c.html);
        assert!(!c.html.contains("title"), "{}", c.html);
    }
}

#[test]
fn remote_images_are_counted_and_never_left_in_the_markup() {
    for c in both(
        "<img src=\"http://t.example/p.gif\"><img src=\"HTTPS://t.example/q.gif\"><img src=\"//t.example/r.gif\">\
         <img src=\"x.gif\" srcset=\"http://t.example/a.png 1x, http://t.example/b.png 2x\">\
         <table background=\"http://t.example/bg.png\"><tr><td background=\"https://t.example/bg2.png\">x</td></tr></table>",
    ) {
        assert_eq!(c.remote_images, 6, "{}", c.html);
        assert!(!c.html.contains("t.example"), "{}", c.html);
        assert!(!c.html.contains("srcset"));
        assert!(!c.html.contains("background"));
    }
}

#[test]
fn css_urls_are_counted_and_dropped() {
    let c = email(
        "<style>p { color: red; background: url(http://t.example/a.png) } @import url(http://t.example/a.css); \
         @font-face { font-family: f; src: url(http://t.example/f.woff) }</style>\
         <p style=\"color: blue; background-image: url('http://t.example/b.png')\">x</p>\
         <div style=\"background:\\75 rl(//t.example/c.png)\">y</div>",
    );
    assert_eq!(c.remote_images, 3, "{}", c.html);
    assert!(!c.html.contains("t.example"), "{}", c.html);
    assert!(c.html.contains("color: red"));
    assert!(c.html.contains("color: blue"));
}

#[test]
fn style_blocks_stay_in_an_email_and_go_from_a_fragment() {
    let html = "<style>p { color: red }</style><style type=\"text/css\">.a { margin: 0 }</style><p class=\"a\" id=\"b\">x</p>";
    let c = email(html);
    assert_eq!(
        c.html,
        "<style>p { color: red }</style><style>.a { margin: 0 }</style><p class=\"a\" id=\"b\">x</p>"
    );
    let c = fragment(html);
    assert_eq!(c.html, "<p>x</p>");
}

#[test]
fn text_that_only_looks_like_a_style_element_stays_text() {
    let c = email("<textarea><style>p{}</style></textarea><p title=\"<style>q{}</style>\">x</p><!-- <style>r{}</style> -->");
    assert!(!c.html.starts_with("<style>"), "{}", c.html);
    assert!(!c.html.contains("q{}</style><"));
}

#[test]
fn a_style_block_cannot_end_early() {
    let c = email("<style>a { content: \"</style><img src=x onerror=alert(1)>\" }</style><b>x</b>");
    // The string ends where the element does, as in a browser; what follows is ordinary markup.
    assert!(!c.html.contains("onerror"), "{}", c.html);
    assert_eq!(c.html.matches("</style>").count(), 1, "{}", c.html);
}

#[test]
fn data_images_stay_and_images_from_the_email_are_put_in_place() {
    let mut cids = HashMap::new();
    cids.insert(
        "logo@x.example".to_string(),
        "data:image/png;base64,AAAA".to_string(),
    );
    let c = clean(
        "<img src=\"cid:LOGO%40x.example\"><img src=\"cid:missing\" alt=\"gone\"><img src=\"data:image/png;base64,BBBB\">\
         <img src=\"data:text/html,<b>\">",
        Mode::Email,
        Arc::new(cids),
    );
    assert_eq!(
        c.html,
        "<img src=\"data:image/png;base64,AAAA\"><img alt=\"gone\"><img src=\"data:image/png;base64,BBBB\"><img>"
    );
    assert_eq!(c.remote_images, 0);
}

#[test]
fn layout_attributes_of_ordinary_email_stay() {
    let c = email(
        "<table width=\"600\" cellpadding=\"0\" bgcolor=\"#fff\"><tr><td valign=\"top\" style=\"padding:0\">\
         <font color=\"red\" face=\"Arial\">x</font></td></tr></table><p dir=\"rtl\">y</p>",
    );
    for keep in [
        "width=\"600\"",
        "cellpadding=\"0\"",
        "bgcolor=\"#fff\"",
        "valign=\"top\"",
        "padding:0",
        "color=\"red\"",
        "dir=\"rtl\"",
    ] {
        assert!(c.html.contains(keep), "{keep} in {}", c.html);
    }
}

#[test]
fn a_title_element_is_not_shown_as_text() {
    let c = email("<title>Newsletter</title><p>x</p>");
    assert!(!c.html.contains("Newsletter"));
}

#[test]
fn a_fragment_drops_css_references_too() {
    let c = fragment(
        "<style>p { background: url(http://t.example/a.png) }</style>\
         <p style=\"color: blue; background-image: url('http://t.example/b.png')\">x</p>",
    );
    assert_eq!(c.html, "<p style=\"color: blue;\">x</p>");
    assert_eq!(c.remote_images, 1);
}

#[test]
fn images_that_come_with_the_email_are_not_remote() {
    for c in both(
        "<table><tr><td background=\"cid:bg@x\" style=\"background:url(cid:bg@x)\">x</td></tr></table>\
         <p style=\"filter:url(#mask)\">y</p>",
    ) {
        assert_eq!(c.remote_images, 0, "{}", c.html);
        assert!(!c.html.contains("cid:") && !c.html.contains("#mask"), "{}", c.html);
    }
    let c = email(
        "<table><tr><td background=\"cid:bg@x\" style=\"background:url(http://t.example/a.png)\">x</td></tr></table>",
    );
    assert_eq!(c.remote_images, 1);
}

#[test]
fn a_fragment_cannot_position_itself_over_the_page() {
    let html = "<div style=\"position:fixed;inset:0;z-index:99999;background:#fff\">sign in</div>\
                <p style=\"POSITION: Sticky !important\">a</p>\
                <p style=\"position:relative;color:red\">b</p>";
    let c = fragment(html);
    assert!(
        !c.html.contains("fixed") && !c.html.contains("z-index"),
        "{}",
        c.html
    );
    assert!(!c.html.contains("sticky"), "{}", c.html);
    assert!(c.html.contains("position:relative;color:red"), "{}", c.html);
    // An email shows in a frame of its own, where this cannot cover anything.
    assert!(email(html).html.contains("position:fixed"));
}

#[test]
fn text_is_made_from_html_in_lines() {
    let t = to_text("<style>p{x:y}</style><h1>A &amp; B</h1><p>one<br>two</p><script>x()</script><p>  three   four </p>");
    assert_eq!(t, "A & B\none\ntwo\nthree four");
}
