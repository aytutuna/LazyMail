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
fn a_fragment_cannot_move_by_inset_functions_variables_outline_or_offsets() {
    for bad in [
        "position:relative; inset:-400px auto auto auto",
        "position:relative; inset-block-start:-400px",
        "position:relative; top:calc(0px - 400px)",
        "margin-top:calc(0px - 900px)",
        "margin-top:calc(9px*-100)",
        "--m:-9999px; margin-top:var(--m)",
        "margin-top:var(--m)",
        "outline:3000px solid #fff",
        "box-shadow:0 0 0 3000px #fff",
        "offset-path:path('M0 0 L0 -900'); offset-distance:100%",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        for word in [
            "inset", "top", "calc", "--", "var(", "outline", "shadow", "offset", "margin",
        ] {
            assert!(!c.html.contains(word), "{word} kept from {bad}: {}", c.html);
        }
        assert!(c.html.contains("color: red"), "{}", c.html);
    }
}

#[test]
fn text_keeps_no_attribute_values() {
    assert_eq!(to_text("<p title=\"a>b\">x</p>"), "x");
}

#[test]
fn text_is_made_from_html_in_lines() {
    let t = to_text("<style>p{x:y}</style><h1>A &amp; B</h1><p>one<br>two</p><script>x()</script><p>  three   four </p>");
    assert_eq!(t, "A & B\none\ntwo\nthree four");
}

#[test]
fn links_are_rewritten_to_the_mail_host_and_numbered() {
    let c = email(
        "<a href=\"https://a.example/p?q=1&amp;r=2\">one</a> <a href=\"mailto:x@y.example\">two</a> \
         <a href=\"https://a.example/p?q=1&amp;r=2\">one</a> <a href=\"javascript:x()\">no</a> \
         <a href=\"https://b.example/\">three</a>",
    );
    assert_eq!(c.links.len(), 3);
    let shown = c.with_link_slots();
    assert!(
        !shown.contains("a.example") && !shown.contains("b.example"),
        "{shown}"
    );
    assert!(!shown.contains("mailto"), "{shown}");
    for (slot, n) in [(0, 0), (1, 1), (2, 0), (3, 2)] {
        let at = shown.match_indices("href=\"").nth(slot).unwrap().0;
        assert!(
            shown[at..].starts_with(&format!("href=\"https://mail.alazy.invalid/l/{n}\"")),
            "{slot}: {shown}"
        );
    }
    // The real addresses stay in the cleaned markup that quoting and pasting use.
    assert!(c.html.contains("https://a.example/p?q=1&amp;r=2"));
}

#[test]
fn a_link_in_a_style_heavy_email_is_numbered_by_its_place_in_the_list() {
    let c = email(
        "<style>a { color: red } a:after { content: \"<a href='x'>\" }</style>\
         <p><a href=\"https://a.example/\" title=\"href=&quot;x&quot;\"><b>go</b></a></p>",
    );
    let shown = c.with_link_slots();
    assert!(
        shown.contains("href=\"https://mail.alazy.invalid/l/0\""),
        "{shown}"
    );
    assert!(shown.contains("title=\"href=&quot;x&quot;\""), "{shown}");
    assert!(!shown.contains("a.example"), "{shown}");
}

#[test]
fn an_email_that_sets_its_colours_says_so() {
    for html in [
        "<p style=\"color:#333\">x</p>",
        "<div style=\"padding:1px; BACKGROUND-COLOR: #fff\">x</div>",
        "<p style=\"background:#eee\">x</p>",
        "<font color=\"red\">x</font>",
        "<table bgcolor=\"#ffffff\"><tr><td>x</td></tr></table>",
        "<style>td { color: #111 }</style><table><tr><td>x</td></tr></table>",
        "<style>@media (prefers-color-scheme: dark) { p { background-color: #000 } }</style><p>x</p>",
    ] {
        assert!(email(html).own_colours, "{html}");
    }
    for html in [
        "<p style=\"border-color:red; outline-color: blue; margin:0\">x</p>",
        "<style>td { border-color: red } a { outline-color: blue }</style><p>x</p>",
        "<p style=\"background-image:url(data:image/png;base64,AAAA)\">x</p>",
        "<font face=\"Arial\">x</font>",
        "<p>style=\"color:red\" and bgcolor=red in the text</p>",
        "<p>&lt;style&gt;p { color: red }&lt;/style&gt;</p>",
    ] {
        assert!(!email(html).own_colours, "{html}");
    }
}

#[test]
fn a_link_that_shows_another_site_is_marked() {
    let links = |html: &str| email(html).links;
    let marked = |shown: &str, to: &str| {
        let l = links(&format!("<a href=\"{to}\">{shown}</a>"));
        assert_eq!(l.len(), 1, "{shown}");
        l[0].mismatch
    };
    assert!(marked(
        "www.paypal.com.secure-login.net",
        "https://secure-login.net/"
    ));
    assert!(marked(
        "https://bank.example/login",
        "http://evil.example/login"
    ));
    assert!(marked("paypal.com", "https://paypal.com.evil.example/"));
    assert!(marked("Sign in at bank.com", "https://evil.example/"));
    assert!(marked("https://paypal.com.", "https://evil.example/"));
    assert!(marked(
        "https://b\u{430}nk.example/",
        "https://bank.example/"
    ));

    assert!(!marked(
        "https://bank.example/login",
        "https://bank.example/other"
    ));
    assert!(!marked("BANK.com.", "https://www.bank.com/"));
    assert!(!marked("www.bank.example", "https://bank.example./x"));
    assert!(!marked("bank.com", "https://news.bank.com/x"));
    assert!(!marked("Read the news", "https://anything.example/"));
    assert!(!marked("click here", "https://anything.example/"));
    assert!(!marked("bob@bank.example", "https://anything.example/"));
    assert!(!marked("write to bob", "mailto:bob@bank.example"));
    assert!(!marked("https://bank.example", "mailto:bob@bank.example"));
}

#[test]
fn file_names_are_not_site_names() {
    for shown in [
        "invoice.pdf",
        "Q3-report.xlsx",
        "node.js",
        "notes.md",
        "Download archive.zip",
    ] {
        let c = email(&format!(
            "<a href=\"https://files.example/d/1\">{shown}</a>"
        ));
        assert!(!c.links[0].mismatch, "{shown}");
    }
}

#[test]
fn every_element_that_reaches_out_goes_on_its_own() {
    for html in [
        "<link rel=\"stylesheet\" href=\"http://x.example/a.css\">",
        "<link rel=\"preload\" href=\"http://x.example/a.png\" as=\"image\">",
        "<iframe src=\"http://x.example/\"></iframe>",
        "<iframe srcdoc=\"<p>x</p>\"></iframe>",
        "<object data=\"http://x.example/a.swf\"></object>",
        "<embed src=\"http://x.example/a.swf\">",
        "<form action=\"http://x.example/\"><input name=a></form>",
        "<meta http-equiv=\"refresh\" content=\"0;url=http://x.example/\">",
        "<base href=\"http://x.example/\">",
    ] {
        for c in both(&format!("{html}<p>text</p>")) {
            assert_eq!(c.html, "<p>text</p>", "{html}");
            assert_eq!(c.remote_images, 0, "{html}");
        }
    }
}

#[test]
fn a_fragment_cannot_pull_itself_out_of_its_place() {
    let c = fragment(
        "<div style=\"margin:0 0 0 -9999px\">a</div><p style=\"MARGIN-TOP: -500px; color: red\">b</p>\
         <p style=\"transform: translate(0,-900px)\">c</p><p style=\"-webkit-transform:scale(9)\">d</p>\
         <p style=\"position:relative; top:-400px\">e</p><p style=\"margin: 0 auto 4px\">f</p>",
    );
    for bad in ["margin:0 0 0", "-9999", "-500", "transform", "-400"] {
        assert!(!c.html.to_lowercase().contains(bad), "{bad} in {}", c.html);
    }
    assert!(c.html.contains("color: red"), "{}", c.html);
    assert!(c.html.contains("margin: 0 auto 4px"), "{}", c.html);
    let e = email("<p style=\"margin-top:-5px\">x</p>");
    assert!(e.html.contains("margin-top:-5px"), "{}", e.html);
}

#[test]
fn an_image_function_and_a_backslash_address_count_as_remote_images() {
    let c = email(
        "<p style=\"background: image('http://t.example/a.png')\">a</p>\
         <img src=\"\\\\t.example\\a.png\"><img src=\"/\\t.example/b.png\"><img src=\"\\/t.example/c.png\">",
    );
    assert_eq!(c.remote_images, 4, "{}", c.html);
}

#[test]
fn text_of_a_table_keeps_its_cells_apart_and_leaves_out_the_title() {
    let t = to_text(
        "<title>Newsletter</title><table><tr><th>Name</th><th>Qty</th></tr>\
         <tr><td>Apples</td><td>3</td></tr></table>",
    );
    assert_eq!(t, "Name Qty\nApples 3");
}

#[test]
fn a_fragment_keeps_only_listed_properties() {
    for bad in [
        "text-shadow:0 -900px 0 #000",
        "border-image:linear-gradient(red,red) 1",
        "border-image-outset:900px",
        "text-indent:-9999px",
        "letter-spacing:-50px",
        "text-underline-offset:900px",
        "text-decoration-thickness:900px",
        "text-decoration:underline 900px",
        "display:flex",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        assert_eq!(
            c.html, "<p style=\" color: red\">x</p>",
            "{bad}: {}",
            c.html
        );
    }
    let c = fragment("<p style=\"text-decoration:underline #123; display:inline-block; border-top-width:1px\">x</p>");
    assert!(
        c.html.contains("underline #123") && c.html.contains("inline-block"),
        "{}",
        c.html
    );
    assert!(c.html.contains("border-top-width"), "{}", c.html);
}

#[test]
fn a_style_element_keeps_its_rules_with_a_title_and_its_media_condition() {
    let c = email("<style title=\"x\" lang=\"en\">p { color: red }</style><p>a</p>");
    assert!(c.html.contains("p { color: red }"), "{}", c.html);
    let c = email(
        "<style media=\"only screen and (max-width:480px)\">p { color: red }</style><p>a</p>",
    );
    assert!(
        c.html.starts_with(
            "<style>@media only screen and (max-width:480px) { p { color: red } }</style>"
        ),
        "{}",
        c.html
    );
    for media in [
        "all}p{color:red}@media all{",
        "screen;x",
        "a'b",
        "a&quot;b",
        "&lt;/style&gt;",
    ] {
        let c = email(&format!(
            "<style media=\"{media}\">p {{ color: red }}</style><p>a</p>"
        ));
        assert!(!c.html.contains("color"), "{media}: {}", c.html);
        assert_eq!(c.html.matches("</style>").count(), 0, "{}", c.html);
    }
}

#[test]
fn srcset_and_image_functions_are_not_counted_twice() {
    let c = email("<img src=\"http://t.example/a.gif\" srcset=\"http://t.example/b.gif 2x\">");
    assert_eq!(c.remote_images, 1, "{}", c.html);
    let c = email("<p style=\"background:image-set(url(http://t.example/a.png) 1x)\">x</p>");
    assert_eq!(c.remote_images, 1, "{}", c.html);
}

#[test]
fn a_line_break_ends_a_string_in_a_style_attribute() {
    for br in ["\n", "&#10;", "&#13;", "&#12;", "\r\n"] {
        let c = fragment(&format!(
            "<p style='color: red; font-family:\"a{br}; position:fixed; top:0; z-index:9; x\"'>x</p>"
        ));
        for gone in ["fixed", "position", "z-index", "font-family"] {
            assert!(!c.html.contains(gone), "{br:?}: {}", c.html);
        }
        assert!(c.html.contains("color: red"), "{br:?}: {}", c.html);
    }
    // An escaped line break continues the string.
    let c = fragment("<p style='font-family:\"a\\n b\"; color: red'>x</p>");
    assert!(c.html.contains("font-family"), "{}", c.html);
}

#[test]
fn a_fragment_keeps_text_inside_its_line() {
    for bad in [
        "line-height:0",
        "line-height:0.5",
        "line-height:50%",
        "line-height:-1",
        "line-height:calc(0px)",
        "font:900px/0 serif",
        "font:12px/1.2 serif",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        assert!(!c.html.contains(&bad[..4]), "{bad}: {}", c.html);
    }
    for good in ["line-height:normal", "line-height:1.4", "line-height:150%"] {
        let c = fragment(&format!("<p style=\"{good}\">x</p>"));
        assert!(c.html.contains(good), "{good}: {}", c.html);
    }
}

#[test]
fn text_decoration_takes_only_keywords_and_colours() {
    for bad in [
        "text-decoration: overline calc(300px) red",
        "text-decoration: overline max(300px, 1px) red",
        "text-decoration: overline min(300px, 400px) red",
        "text-decoration: overline clamp(1px, 300px, 400px) red",
    ] {
        let c = fragment(&format!("<p style=\"{bad}\">x</p>"));
        assert!(!c.html.contains("decoration"), "{bad}: {}", c.html);
    }
    for good in [
        "text-decoration: underline rgb(1, 2, 3)",
        "text-decoration: line-through solid #abc",
    ] {
        let c = fragment(&format!("<p style=\"{good}\">x</p>"));
        assert!(c.html.contains("decoration"), "{good}: {}", c.html);
    }
}

#[test]
fn margins_with_a_minus_sign_anywhere_go() {
    for bad in [
        "margin:0 0 0-900px",
        "margin:5%-900px",
        "margin-left:-5px",
        "margin:0 calc(1px)",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        assert!(!c.html.contains("margin"), "{bad}: {}", c.html);
    }
    let c = fragment("<p style=\"margin:0 auto 4px 1.5em\">x</p>");
    assert!(c.html.contains("margin:0 auto 4px 1.5em"), "{}", c.html);
}

#[test]
fn a_fragment_has_no_height_and_no_string_markers() {
    for bad in [
        "height:0",
        "max-height:0",
        "list-style:\"x\" inside",
        "list-style-type:&#39;x&#39;",
        "list-style-type:symbols(cyclic \"a\")",
    ] {
        let c = fragment(&format!("<ul style='{bad}; color: red'><li>x</li></ul>"));
        assert!(
            !c.html.contains("height") && !c.html.contains("list-style"),
            "{bad}: {}",
            c.html
        );
    }
    let c = fragment("<ul style=\"list-style:square inside\"><li>x</li></ul>");
    assert!(c.html.contains("square inside"), "{}", c.html);
}

#[test]
fn ordinary_quoted_mail_keeps_its_look() {
    let html = "<blockquote style=\"color:#333; font-family:'Segoe UI', Arial, sans-serif; \
                font-size:14px; line-height:1.5; border-left:2px solid #ccc; padding:0 0 0 12px; \
                margin:0 0 0 4px; background:rgb(250, 250, 250); text-decoration:underline #123\">x</blockquote>";
    let c = fragment(html);
    for kept in [
        "color:#333",
        "font-family:'Segoe UI', Arial, sans-serif",
        "font-size:14px",
        "line-height:1.5",
        "border-left:2px solid #ccc",
        "padding:0 0 0 12px",
        "margin:0 0 0 4px",
        "background:rgb(250, 250, 250)",
        "text-decoration:underline #123",
    ] {
        assert!(c.html.contains(kept), "{kept}: {}", c.html);
    }
}

#[test]
fn a_broken_string_in_an_email_still_loses_what_it_names() {
    let c = email(
        "<p style='font-family:\"a\n; background:url(http://t.example/a.png); color:red'>x</p>",
    );
    assert!(!c.html.contains("url("), "{}", c.html);
    assert_eq!(c.remote_images, 1);
}

#[test]
fn srcset_is_counted_once_in_either_order_and_per_image() {
    let c = email("<img src=\"http://t.example/a\"><img srcset=\"http://t.example/b 1x\">");
    assert_eq!(c.remote_images, 2, "{}", c.html);
    let c = email("<img srcset=\"http://t.example/b 1x\" src=\"http://t.example/a\">");
    assert_eq!(c.remote_images, 1, "{}", c.html);
    let c = email("<img src=\"http://t.example/a\" srcset=\"http://t.example/b 1x\">");
    assert_eq!(c.remote_images, 1, "{}", c.html);
    let c = email("<img srcset=\"http://t.example/b 1x\"><img src=\"http://t.example/a\">");
    assert_eq!(c.remote_images, 2, "{}", c.html);
    let c = email("<img data-end=\"\" src=\"http://t.example/a\"><img src=\"http://t.example/b\">");
    assert_eq!(c.remote_images, 2, "{}", c.html);
    assert!(!c.html.contains("data-end"), "{}", c.html);
}
