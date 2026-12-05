use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{bound::Budget, clean, clean_email, run, text_to_html, to_text, Cleaned, Mode};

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
    assert!(c.html.contains("color:red"));
    assert!(c.html.contains("color:blue"));
}

#[test]
fn style_blocks_stay_in_an_email_and_go_from_a_fragment() {
    let html = "<style>p { color: red }</style><style type=\"text/css\">.a { margin: 0 }</style><p class=\"a\" id=\"b\">x</p>";
    let c = email(html);
    assert_eq!(
        c.html,
        "<style>p{color:red}</style><style>.a{margin:0}</style><p class=\"a\" id=\"b\">x</p>"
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
    assert_eq!(c.html, "<p style=\"color:blue\">x</p>");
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
    assert!(!c.html.contains("relative"), "{}", c.html);
    assert!(c.html.contains("color:red"), "{}", c.html);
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
        assert!(c.html.contains("color:red"), "{}", c.html);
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
    assert!(c.html.contains("color:red"), "{}", c.html);
    assert!(!c.html.contains("margin"), "{}", c.html);
    let e = email("<p style=\"margin-top:-5px\">x</p>");
    assert!(e.html.contains("margin-top:-5px"), "{}", e.html);
}

#[test]
fn an_image_function_does_not_count_but_backslash_addresses_do() {
    let c = email(
        "<p style=\"background: image('http://t.example/a.png')\">a</p>\
         <img src=\"\\\\t.example\\a.png\"><img src=\"/\\t.example/b.png\"><img src=\"\\/t.example/c.png\">",
    );
    assert_eq!(c.remote_images, 3, "{}", c.html);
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
        assert_eq!(c.html, "<p style=\"color:red\">x</p>", "{bad}: {}", c.html);
    }
    let c = fragment("<p style=\"text-decoration:underline #123; display:inline-block; border-top-width:1px\">x</p>");
    assert_eq!(c.html, "<p style=\"text-decoration:underline #123\">x</p>");
}

#[test]
fn a_style_element_keeps_its_rules_with_a_title_and_its_media_condition() {
    let c = email("<style title=\"x\" lang=\"en\">p { color: red }</style><p>a</p>");
    assert!(c.html.contains("p{color:red}"), "{}", c.html);
    let c = email(
        "<style media=\"only screen and (max-width:480px)\">p { color: red }</style><p>a</p>",
    );
    assert!(
        c.html
            .starts_with("<style>@media only screen and (max-width:480px){p{color:red}}</style>"),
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
    assert_eq!(c.remote_images, 0, "{}", c.html);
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
        assert!(c.html.contains("color:red"), "{br:?}: {}", c.html);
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
    for good in ["line-height:normal", "line-height:1.4", "line-height:2"] {
        let c = fragment(&format!("<p style=\"{good}; color: red\">x</p>"));
        assert!(!c.html.contains("line-height"), "{good}: {}", c.html);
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
        "text-decoration: line-through #abc",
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
        "margin:0 auto 4px 1em",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        assert!(!c.html.contains("margin"), "{bad}: {}", c.html);
    }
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
    let c = fragment("<ul style=\"list-style-type:square\"><li>x</li></ul>");
    assert!(c.html.contains("list-style-type:square"), "{}", c.html);
}

#[test]
fn ordinary_quoted_mail_keeps_its_look() {
    let html = "<blockquote style=\"color:#333; font-family:'Segoe UI', Arial, sans-serif; \
                font-size:14px; line-height:1.5; border-left:2px solid #ccc; padding:0 0 0 12px; \
                margin:0 0 0 4px; background-color:rgb(250, 250, 250); text-decoration:underline #123\">x</blockquote>";
    let c = fragment(html);
    for kept in [
        "color:#333",
        "font-family:&quot;Segoe UI&quot;, Arial, sans-serif",
        "font-size:14px",
        "background-color:rgb(250, 250, 250)",
        "text-decoration:underline #123",
    ] {
        assert!(c.html.contains(kept), "{kept}: {}", c.html);
    }
    for gone in ["line-height", "border", "padding", "margin"] {
        assert!(!c.html.contains(gone), "{gone}: {}", c.html);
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

/// The CSS left in cleaned markup: style attribute values and style element texts, read back.
fn css_of(html: &str) -> String {
    let mut out = String::new();
    for (open, close) in [("style=\"", '"'), ("<style>", '<')] {
        let mut rest = html;
        while let Some(i) = rest.find(open) {
            rest = &rest[i + open.len()..];
            let end = rest.find(close).unwrap_or(rest.len());
            out.push_str(
                &rest[..end]
                    .replace("&quot;", "\"")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&"),
            );
            out.push('\n');
        }
    }
    out
}

/// The CSS without its strings, which is where a browser sees property names and functions.
fn bare(css: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    let mut chars = css.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(_), '\\') => {
                chars.next();
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, c) => out.push(c),
        }
    }
    out
}

#[test]
fn a_line_break_in_a_string_ends_it_in_every_form() {
    for br in [
        "\n",
        "&#10;",
        "&#13;",
        "&#12;",
        "\r\n",
        "\r",
        "\x0c",
        "&#13;&#10;",
    ] {
        let c = fragment(&format!(
            "<p style='color:red; font-family:\"a{br}; position:fixed; top:0; z-index:9; x\"'>x</p>"
        ));
        let css = bare(&css_of(&c.html));
        for gone in ["fixed", "position", "z-index", "top", "font-family"] {
            assert!(!css.contains(gone), "{br:?}: {}", c.html);
        }
        assert!(css.contains("color:red"), "{br:?}: {}", c.html);
        let c = email(&format!(
            "<p style='font-family:\"a{br}; background:url(http://t.example/a.png); color:red'>x</p>"
        ));
        assert_eq!(c.remote_images, 1, "{br:?}: {}", c.html);
        assert!(!c.html.contains("t.example"), "{br:?}: {}", c.html);
    }
}

#[test]
fn a_comment_cannot_be_formed_from_what_is_left() {
    let attack = "color:blue//**/*;font-family:\"*/;position:fixed;top:0;z-index:9;x:\"";
    for c in both(&format!("<p style='{attack}'>x</p>")) {
        let css = bare(&css_of(&c.html));
        for gone in ["fixed", "position", "z-index", "top"] {
            assert!(!css.contains(gone), "{}", c.html);
        }
    }
    let c = email(&format!(
        "<style>p{{{attack}}} q{{color:red}}</style><p>x</p>"
    ));
    let css = bare(&css_of(&c.html));
    assert!(
        !css.contains("position") && css.contains("q{color:red}"),
        "{}",
        c.html
    );
}

#[test]
fn a_line_break_after_a_hex_escape_still_spells_url() {
    for br in ["&#13;&#10;", "&#10;", "&#13;", "&#12;", "\r\n", " "] {
        for template in [
            "background:u\\72{br}l(http://t.example/a.png)",
            "background:image-set(u\\72{br}l(http://t.example/a.png) 1x)",
            "background:-webkit-image-set(u\\72{br}l(http://t.example/a.png) 1x)",
            "cursor:u\\72{br}l(http://t.example/a.png), auto",
            "list-style-image:u\\72{br}l(http://t.example/a.png)",
            "background:\\69{br}mage-set('http://t.example/a.png' 1x)",
        ] {
            let value = template.replace("{br}", br);
            let e = email(&format!("<p style=\"{value}; color: red\">x</p>"));
            assert_eq!(
                e.remote_images as usize,
                e.image_addresses.len(),
                "{value:?}: {}",
                e.html
            );
            assert!(!e.html.contains("t.example"), "{value:?}: {}", e.html);
            assert!(e.html.contains("color:red"), "{value:?}: {}", e.html);
            let f = fragment(&format!("<p style=\"{value}; color: red\">x</p>"));
            assert!(!f.html.contains("t.example"), "{value:?}: {}", f.html);
            assert!(f.html.contains("color:red"), "{value:?}: {}", f.html);
            let raw = br
                .replace("&#13;", "\r")
                .replace("&#10;", "\n")
                .replace("&#12;", "\x0c");
            let sheet = template.replace("{br}", &raw);
            let s = email(&format!(
                "<style>p {{ {sheet}; color: red }}</style><p>x</p>"
            ));
            assert_eq!(
                s.remote_images as usize,
                s.image_addresses.len(),
                "{value:?}: {}",
                s.html
            );
            assert!(!s.html.contains("t.example"), "{value:?}: {}", s.html);
        }
    }
}

#[test]
fn inline_parts_cannot_grow_over_the_lines_around_them() {
    for bad in [
        "padding-top:600px",
        "padding:600px",
        "padding:10px",
        "padding:2px 600px 2px 2px; display:inline",
        "padding-bottom:5px",
        "border-top:600px solid red",
        "border-top-width:700px",
        "border:5px solid red",
        "border-width:2px 2px 9px",
        "border-bottom:thick solid red",
        "border-radius:600px",
        "display:inline; padding:600px; background-color:#fff",
    ] {
        let c = fragment(&format!("<span style=\"{bad}; color: red\">x</span>"));
        let css = bare(&css_of(&c.html));
        for gone in ["padding", "border"] {
            assert!(!css.contains(gone), "{bad}: {}", c.html);
        }
        assert!(css.contains("color:red"), "{bad}: {}", c.html);
    }
    let c = fragment(
        "<span style=\"display:inline; padding:2px 12px; border:1px solid #ccc\">x</span>",
    );
    assert_eq!(c.html, "<span style=\"display:inline\">x</span>");
}

#[test]
fn text_stays_inside_its_line_and_its_size() {
    for bad in [
        "line-height:100%",
        "line-height:99px",
        "line-height:0.9",
        "font-size:300px",
        "font-size:7px",
        "font-size:33px",
        "font-size:500%",
        "font-size:3em",
        "font-size:larger",
        "vertical-align:500px",
        "letter-spacing:50px",
        "word-spacing:50px",
        "height:0",
        "min-height:900px",
    ] {
        let c = fragment(&format!(
            "<div style=\"{bad}; color: red\">a<span style=\"font-size:500px\">b</span></div>"
        ));
        let css = bare(&css_of(&c.html));
        for gone in [
            "line-height",
            "font-size",
            "vertical",
            "spacing",
            "height",
            "500",
        ] {
            assert!(!css.contains(gone), "{bad}: {}", c.html);
        }
        assert!(css.contains("color:red"), "{bad}: {}", c.html);
    }
    for good in [
        "font-size:14px",
        "font-size:8px",
        "font-size:32px",
        "font-size:12pt",
    ] {
        let c = fragment(&format!("<p style=\"{good}\">x</p>"));
        assert!(c.html.contains(good), "{good}: {}", c.html);
    }
    for bad in [
        "font-size:120%",
        "font-size:small",
        "line-height:1",
        "line-height:1.5",
    ] {
        let c = fragment(&format!("<p style=\"{bad}\">x</p>"));
        assert!(!c.html.contains("style"), "{bad}: {}", c.html);
    }
}

#[test]
fn escaped_names_and_values_are_read_as_the_browser_reads_them() {
    for bad in [
        "position:\\66 ixed",
        "position:\\66ixed",
        "p\\6fsition:fixed",
        "POSITION:FIXED",
        "margin-top:\\2d 900px",
        "margin-top:\\2D900px",
        "margin-top:-\\39 00px",
        "display:\\6e one",
        "d\\69splay:none",
        "background:\\75 rl(http://t.example/a.png)",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        let css = bare(&css_of(&c.html));
        for gone in [
            "fixed",
            "position",
            "margin",
            "none",
            "display",
            "t.example",
            "\\",
        ] {
            assert!(!css.contains(gone), "{bad}: {}", c.html);
        }
        assert!(css.contains("color:red"), "{bad}: {}", c.html);
    }
    let c = fragment("<p style=\"\\63 olor:\\72 ed\">x</p>");
    assert!(c.html.contains("color:red"), "{}", c.html);
}

#[test]
fn important_does_not_change_what_is_kept() {
    for bad in [
        "position:fixed!important",
        "position:fixed ! important",
        "position: fixed !IMPORTANT",
        "position:fixed /**/ ! /**/ important",
        "display:none !important",
        "margin-top:-9px!important",
    ] {
        let c = fragment(&format!("<p style=\"{bad}; color: red\">x</p>"));
        assert_eq!(css_of(&c.html).trim(), "color:red", "{bad}: {}", c.html);
    }
    // A quoted part keeps no priority, so the page it sits in can still override it.
    let c = fragment("<p style=\"color:red !important; font-weight:bold!important\">x</p>");
    assert!(
        c.html.contains("color:red;font-weight:bold\""),
        "{}",
        c.html
    );
    let c = email("<p style=\"color:red ! important\">x</p>");
    assert!(c.html.contains("color:red !important"), "{}", c.html);
}

#[test]
fn html_comment_markers_do_not_hide_anything() {
    let c = email(
        "<style><!-- p { color: red } --> q { position: fixed } <!-- b { color: blue } --></style><p>x</p>",
    );
    let css = css_of(&c.html);
    for kept in ["p{color:red}", "q{position:fixed}", "b{color:blue}"] {
        assert!(css.contains(kept), "{}", c.html);
    }
    assert!(!css.contains("--"), "{}", c.html);
    for c in both("<p style=\"--> position:fixed; <!-- top:0; color:red\">x</p>") {
        let css = bare(&css_of(&c.html));
        assert!(
            !css.contains("position") && !css.contains("top"),
            "{}",
            c.html
        );
    }
}

#[test]
fn a_fragment_keeps_no_display_none_and_an_email_keeps_it() {
    let html = "<p style=\"display:none; color:red\">x</p>";
    assert!(!fragment(html).html.contains("display"));
    assert!(email(html).html.contains("display:none"));
}

#[test]
fn an_email_style_sheet_keeps_media_rules_and_inline_styles() {
    let c = email(
        "<style>.a{color:#111;font-family:Arial,sans-serif;padding:0 20px} \
         @media only screen and (max-width:600px){.col{width:100% !important;display:block}} \
         @font-face{font-family:f;src:url(http://t.example/f.woff)} \
         @supports (display:grid){.g{display:grid}}</style>\
         <table style=\"width:600px;background-color:#fff;border:1px solid #ddd\"><tr><td class=\"a\" style=\"padding:20px 10px;font-size:300px\">x</td></tr></table>",
    );
    let css = css_of(&c.html);
    for kept in [
        ".a{color:#111;font-family:Arial,sans-serif;padding:0 20px}",
        "@media only screen and (max-width:600px){.col{width:100% !important;display:block}}",
        "width:600px;background-color:#fff;border:1px solid #ddd",
        "padding:20px 10px;font-size:300px",
    ] {
        assert!(css.contains(kept), "{kept}: {css}");
    }
    for gone in ["font-face", "t.example", "supports", "grid"] {
        assert!(!css.contains(gone), "{gone}: {css}");
    }
    assert_eq!(c.remote_images, 0);
    assert!(c.own_colours);
}

#[test]
fn a_remote_picture_in_a_dropped_rule_is_counted_once_per_image() {
    let c = email(
        "<style>p{background:url(http://t.example/a.png),url(//t.example/b.png)} \
         q{background:image-set(url(http://t.example/c.png) 1x,url(http://t.example/d.png) 2x)} \
         r{background:url(cid:x@y); filter:url(#m); list-style:url(data:image/png;base64,AAAA)} \
         @media (min-width:1px){s{background:url('https:\\\\t.example/e.png')}}</style><p>x</p>",
    );
    assert_eq!(c.remote_images, 2, "{}", c.html);
    let css = css_of(&c.html);
    assert!(
        !css.contains("t.example") && !css.contains("cid:") && !css.contains("#m"),
        "{css}"
    );
    assert!(css.contains("data:image/png;base64,AAAA"), "{css}");
}

#[test]
fn a_style_sheet_cannot_end_its_element_or_start_a_tag() {
    for css in [
        "a{content:\"</style><img src=x onerror=1>\"}",
        "a{content:\"\\3c /style><img src=x onerror=1>\"}",
        "a{content:\"\\3C/style><img src=x onerror=1>\"}",
        "a\\3c /style><img src=x onerror=1>{color:red}",
        "@media x\\<{a{color:red}}",
        "a{font-family:\\3c /style><img src=x onerror=1>}",
    ] {
        let c = email(&format!("<style>{css}</style><p>x</p>"));
        let inside = c.html.split("</style>").next().unwrap();
        assert!(
            !inside.trim_start_matches("<style>").contains('<'),
            "{css}: {}",
            c.html
        );
    }
    for css in [
        "a{content:\"\\3c /style><img src=x onerror=1>\"}",
        "a{font-family:\\3c /style><img src=x onerror=1>}",
    ] {
        let c = email(&format!("<style>{css}</style><p>x</p>"));
        assert!(!c.html.contains("<img"), "{css}: {}", c.html);
    }
}

#[test]
fn a_srcset_of_pictures_inside_the_email_is_not_remote() {
    for html in [
        "<img srcset=\"data:image/png;base64,AAAA 1x, data:image/png;base64,BBBB 2x\">",
        "<img srcset=\"cid:a@x 1x,cid:b@x 2x\">",
        "<img srcset=\"DATA:image/png;base64,AAAA\">",
        "<img srcset=\"data:image/png;base64,AAAA,http://t.example/b.png\">",
        "<img srcset=\"\">",
    ] {
        for c in both(html) {
            assert_eq!(c.remote_images, 0, "{html}: {}", c.html);
            assert!(!c.html.contains("srcset"), "{}", c.html);
        }
    }
    for html in [
        "<img srcset=\"data:image/png;base64,AAAA 1x, http://t.example/b.png 2x\">",
        "<img srcset=\"http://t.example/a.png\">",
        "<img srcset=\"cid:a@x 1x, //t.example/a.png 2x\">",
    ] {
        for c in both(html) {
            assert_eq!(c.remote_images, 1, "{html}: {}", c.html);
        }
    }
}

#[test]
fn deeply_nested_blocks_are_dropped_without_a_crash() {
    let deep = format!("{}{}", "(".repeat(100_000), ")".repeat(100_000));
    for c in both(&format!("<p style=\"margin:{deep}; color:red\">x</p>")) {
        assert_eq!(css_of(&c.html).trim(), "color:red", "{}", c.html.len());
    }
    let c = email(&format!(
        "<style>p{{margin:{deep}}} @media {deep}{{p{{color:blue}}}} q{{color:red}}</style><p>x</p>"
    ));
    assert!(css_of(&c.html).contains("q{color:red}"));
}

#[test]
fn a_fragment_keeps_nothing_that_can_move_or_grow_a_box() {
    for bad in [
        "font-size:48px; padding:1em",
        "padding:.5ex",
        "font-size:48px;line-height:1",
        "padding:4px 16px;border:4px solid red",
        "text-decoration:overline wavy",
        "text-decoration:underline wavy",
        "text-decoration:underline solid",
        "text-decoration-line:overline",
        "text-decoration-thickness:20px",
        "font-size:200%",
        "font-size:2em",
    ] {
        let c = fragment(&format!("<p style=\"{bad}\">x</p>"));
        assert_eq!(c.html, "<p>x</p>", "{bad}");
    }
    let mut nested = String::from("x");
    for _ in 0..8 {
        nested = format!("<div style=\"font-size:200%;line-height:1\">{nested}</div>");
    }
    let c = fragment(&nested);
    assert!(
        !c.html.contains("style") && !c.html.contains("font-size"),
        "{}",
        c.html
    );
}

#[test]
fn big_and_small_lose_their_tags_in_a_fragment_and_stay_in_an_email() {
    let html = format!("{}x{}", "<big>".repeat(25), "</big>".repeat(25));
    let c = fragment(&html);
    assert_eq!(c.html, "x");
    assert_eq!(fragment("<small>a</small><big>b</big>").html, "ab");
    assert!(email(&html).html.contains("<big>"));
}

#[test]
fn headings_lose_their_tags_in_a_fragment_and_stay_in_an_email() {
    let nested = format!(
        "{}\u{1fa}{}",
        "<h1 style=\"display:inline\"><span>".repeat(5),
        "</span></h1>".repeat(5)
    );
    let c = fragment(&nested);
    assert!(!c.html.contains("<h1"), "{}", c.html);
    let blocks = format!("{}x{}", "<h1><div>".repeat(12), "</div></h1>".repeat(12));
    assert!(!fragment(&blocks).html.contains("<h"));
    assert!(email("<h2>a</h2>").html.contains("<h2>"));
}

#[test]
fn a_fragment_reads_large_font_sizes_as_five() {
    let size = |v: &str| fragment(&format!("<font size=\"{v}\">x</font>")).html;
    for v in ["7", "6", "+4", "+3", "99999999999999999999", "9px"] {
        assert_eq!(size(v), "<font size=\"5\">x</font>", "{v}");
    }
    for v in ["5", "+2", "-3", "1"] {
        assert_eq!(size(v), format!("<font size=\"{v}\">x</font>"), "{v}");
    }
    assert_eq!(size("big"), "<font>x</font>");
    assert!(email("<font size=\"7\">x</font>")
        .html
        .contains("size=\"7\""));
}

#[test]
fn ordinary_quoted_mail_keeps_colours_fonts_and_links() {
    let html = "<div style=\"color:#222; background-color:#fafafa; font-family:Arial, sans-serif; \
                font-size:11pt; text-align:center; direction:rtl; unicode-bidi:embed\">\
                <b>bold</b> <i style=\"font-style:italic\">it</i> \
                <span style=\"font-weight:700; text-decoration:underline\">u</span> \
                <span style=\"text-decoration:line-through red\">s</span> \
                <a href=\"https://example.com/a\">link</a></div>";
    let c = fragment(html);
    for kept in [
        "color:#222",
        "background-color:#fafafa",
        "font-family:Arial, sans-serif",
        "font-size:11pt",
        "text-align:center",
        "direction:rtl",
        "unicode-bidi:embed",
        "font-style:italic",
        "font-weight:700",
        "text-decoration:underline",
        "text-decoration:line-through red",
        "<b>bold</b>",
        "href=\"https://example.com/a\"",
    ] {
        assert!(c.html.contains(kept), "{kept}: {}", c.html);
    }
}

#[test]
fn whitespace_before_data_is_not_a_data_address() {
    for lead in ["\u{a0}", "\u{3000}", "\u{2028}"] {
        let css = [
            format!("background:url(\"{lead}data:image/png,x\")"),
            format!("background:url({lead}data:image/png,x)"),
        ];
        for decl in &css {
            let c = email(&format!("<p style='{decl}; color:red'>x</p>"));
            assert_eq!(c.remote_images, 0, "{decl:?}: {}", c.html);
            assert!(!c.html.contains("data:"), "{decl:?}: {}", c.html);
            let c = email(&format!("<style>p{{{decl}; color:red}}</style><p>x</p>"));
            assert_eq!(c.remote_images, 0, "{decl:?}: {}", c.html);
            assert!(!c.html.contains("data:"), "{decl:?}: {}", c.html);
        }
        let c = email(&format!(
            "<table background=\"{lead}data:image/png,x\"><tr><td>x</td></tr></table>"
        ));
        assert_eq!(c.remote_images, 0, "{lead:?}: {}", c.html);
        assert!(!c.html.contains("data:"), "{lead:?}: {}", c.html);
    }
    let c = email("<p style=\"background:url(' data:image/png,x')\">x</p>");
    assert!(c.html.contains("data:image/png,x"), "{}", c.html);
}

#[test]
fn a_backslash_before_a_line_break_cannot_escape_what_follows() {
    let c = email("<style>p{--x:a \\\n}q{color:blue}</style><p>x</p>");
    let css = css_of(&c.html);
    assert!(css.contains("q{color:blue}"), "{css}");
    assert!(!css.contains('\\'), "{css}");
    let c = email("<p style=\"--x:a \\\n; color:red\">x</p>");
    assert_eq!(css_of(&c.html).trim(), "color:red", "{}", c.html);
}

#[test]
fn a_hundred_thousand_nested_blocks_do_not_hold_the_cleaner() {
    let deep = format!("{}x{}", "<div>".repeat(100_000), "</div>".repeat(100_000));
    let start = std::time::Instant::now();
    for c in both(&deep) {
        assert!(c.html.matches("<div>").count() <= super::bound::MAX_DEPTH);
    }
    // Closing tags the parser ignores do not hide the depth from the tag limit.
    let hidden = "<div><table><tr><td></div>".repeat(20_000);
    assert!(email(&hidden).html.matches("<div>").count() <= super::bound::MAX_DEPTH);
    assert!(to_text(&deep).len() < deep.len());
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    let ordinary = "<p>a</p><table><tr><td>b<br></td></tr></table>".repeat(1_000);
    assert_eq!(email(&ordinary).html.matches("<p>").count(), 1_000);
}

#[test]
fn a_fragment_drops_bidi_overrides_and_an_email_keeps_them() {
    let html = "<span>\u{202e} reversed after</span> suffix \u{2066}x\u{2069}\u{202a}\u{202c}";
    assert_eq!(fragment(html).html, "<span> reversed after</span> suffix x");
    assert!(email(html).html.contains('\u{202e}'));
}

#[test]
fn a_fragment_has_no_align_attribute_to_float_a_box() {
    let html = "<img align=\"left\" width=\"200\" src=\"data:image/png;base64,AAAA\">\
        <table align=\"left\" bgcolor=\"red\"><tr><td align=\"right\">q</td></tr></table><hr align=\"left\">";
    let c = fragment(html);
    assert!(!c.html.contains("align"), "{}", c.html);
    assert!(c.html.contains("bgcolor"));
    assert!(email(html).html.contains("align=\"left\""));
}

#[test]
fn many_formatting_tags_with_attributes_cannot_blow_up_the_output() {
    let fonts: String = (0..3000)
        .map(|n| format!("<font color=\"#{n:06}\">"))
        .collect();
    let paras = "<p>x</p>".repeat(3000);
    let attack = format!("{fonts}{paras}");
    let c = fragment(&attack);
    assert!(c.html.len() < 200_000, "{}", c.html.len());
    assert!(email(&attack).html.len() < 200_000);
    assert!(to_text(&attack).len() < 200_000);
    // Closed ones, as in a newsletter, and plain ones are no concern.
    let links = "<a href=\"https://a.example/x\">l</a>".repeat(900);
    assert_eq!(email(&links).links.len(), 1);
    assert!(email(&"<b>x</b>".repeat(3000)).html.matches("<b>").count() == 3000);
    let few: String = (0..60)
        .map(|n| format!("<font color=\"#{n:06}\">"))
        .collect();
    let few = format!("{few}{}", "<p>x</p>".repeat(100));
    assert_eq!(fragment(&few).html.matches("<p>").count(), 100);
}

#[test]
fn stray_closing_tags_are_counted_against_the_limit() {
    let attack = format!("{}{}", "<i>".repeat(511), "</x>".repeat(500_000));
    let start = std::time::Instant::now();
    assert!(fragment(&attack).html.len() < 10_000);
    assert!(email(&attack).html.len() < 10_000);
    assert!(to_text(&attack).len() < 10_000);
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn a_document_cut_at_the_limits_says_so() {
    let deep = "<div>".repeat(600);
    assert!(email(&deep).shortened);
    assert!(fragment(&deep).shortened);
    assert!(email(&"<span>x</span>".repeat(260_000)).shortened);
    assert!(!email(&"<span>x</span>".repeat(9_000)).shortened);
    assert!(!email("<p>a</p>").shortened);
}

fn marks_in(html: &str) -> usize {
    html.chars()
        .filter(|c| ('\u{300}'..'\u{370}').contains(c) || ('\u{f71}'..'\u{fbd}').contains(c))
        .count()
}

fn fonts_then_blocks(fonts: usize, slash: bool, blocks: usize) -> String {
    let mut html: String = (0..fonts)
        .map(|k| {
            if slash {
                format!("<div><font/color=\"#{k:06x}\"></div>")
            } else {
                format!("<div><font color=\"#{k:06x}\"></div>")
            }
        })
        .collect();
    html.push_str(&"<div>x</div>".repeat(blocks));
    html
}

#[test]
fn rebuilt_formatting_elements_are_bounded_where_the_parser_builds_them() {
    for (fonts, slash, blocks) in [(1000, false, 7900), (2500, true, 5000)] {
        let attack = fonts_then_blocks(fonts, slash, blocks);
        let start = std::time::Instant::now();
        for c in both(&attack) {
            assert!(c.html.len() < 4_000_000, "{}", c.html.len());
            assert!(c.shortened);
        }
        assert!(to_text(&attack).len() < 4_000_000);
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }
}

#[test]
fn elements_left_open_by_valid_html_are_not_cut() {
    let ul = format!("<ul>{}</ul><p>END-MARKER</p>", "<li>x".repeat(600));
    let rows = format!(
        "<table>{}</table><p>END-MARKER</p>",
        "<tr><td>a<td>b".repeat(300)
    );
    let paras = format!("{}<div>END-MARKER</div>", "<p>x".repeat(600));
    for html in [ul, rows, paras] {
        for c in both(&html) {
            assert!(!c.shortened);
            assert!(c.html.contains("END-MARKER"));
        }
        assert!(to_text(&html).contains("END-MARKER"));
    }
}

#[test]
fn a_long_table_and_a_long_newsletter_are_not_cut() {
    let table = format!(
        "<table>{}</table><p>END-MARKER</p>",
        "<tr><td style=\"padding:4px\">cell a</td><td>cell b</td></tr>".repeat(2_100)
    );
    assert!(table.len() > 100_000);
    for c in both(&table) {
        assert!(!c.shortened);
        assert_eq!(c.html.matches("<tr>").count(), 2_100);
        assert!(c.html.contains("END-MARKER"));
    }
    let section = "<table><tr><td><font face=\"Arial\"><b>Title</b> text \
        <a href=\"https://a.example/x\">link</a> <i>more</i></font></td></tr></table>\
        <div><span>line</span><br></div>";
    let news = format!("{}<p>END-MARKER</p>", section.repeat(400));
    for c in both(&news) {
        assert!(!c.shortened);
        assert!(c.html.contains("END-MARKER"));
    }
}

#[test]
fn ordinary_quoted_mail_and_vietnamese_text_are_unchanged() {
    let html = "<blockquote><p>On Mon, Ana wrote:</p><p>Ti\u{1ebf}ng Vi\u{1ec7}t: \
        Nguy\u{1ec5}n V\u{103}n H\u{1ea3}i \u{1edf} H\u{e0} N\u{1ed9}i, th\u{1ead}t tuy\u{1ec7}t \
        v\u{1edd}i.</p><p>Caf\u{e9}, na\u{ef}ve, \u{c5}ngstr\u{f6}m</p></blockquote>";
    assert_eq!(fragment(html).html, html);
    let parts = "<p>Vie\u{323}\u{302}t Nam, \u{1ea4} \u{1ea5}</p>";
    assert_eq!(fragment(parts).html, parts);
}

// The limit is for a release build; debug builds of the dependencies run about ten times slower.
fn timed(limit_secs: u64, html: &str) -> [Cleaned; 2] {
    let limit_secs = limit_secs * if cfg!(debug_assertions) { 10 } else { 1 };
    let start = std::time::Instant::now();
    let both = both(html);
    let text = to_text(html);
    assert!(text.len() < 4_000_000);
    assert!(
        start.elapsed().as_secs() < limit_secs,
        "{} bytes took {:?}",
        html.len(),
        start.elapsed()
    );
    both
}

#[test]
fn distinct_formatting_elements_with_attributes_do_not_cost_seconds() {
    let attrs: String = (0..20).map(|a| format!(" a{a}")).collect();
    let nested: String = (0..1000).map(|k| format!("<b{attrs} z={k}>")).collect();
    let html = format!("{nested}{}", "<b></b>".repeat(8_900));
    for c in timed(5, &html) {
        assert!(c.shortened);
    }
    let many: String = (0..200).map(|a| format!(" a{a}")).collect();
    let nested: String = (0..500).map(|k| format!("<b{many} z={k}>")).collect();
    let html = format!("{nested}{}", "<b></b>".repeat(9_400));
    for c in timed(5, &html) {
        assert!(c.shortened);
    }
}

#[test]
fn long_runs_of_ampersands_stay_fast() {
    for html in [
        "&".repeat(1_000_000),
        "x&y ".repeat(250_000),
        "\u{a0}".repeat(490_000),
        "&amp;".repeat(200_000),
    ] {
        timed(5, &html);
    }
}

#[test]
fn one_tag_with_a_hundred_thousand_attributes_stays_fast() {
    let attrs: String = (0..120_000).map(|a| format!(" a{a}")).collect();
    let html = format!("<b{attrs}>x</b>");
    for c in timed(8, &html) {
        assert!(c.shortened);
    }
    let few: String = (0..300).map(|a| format!(" a{a}")).collect();
    let c = email(&format!("<td{few}>x</td>"));
    assert!(c.shortened || c.html.matches('=').count() == 0);
}

#[test]
fn ordinary_long_reports_and_digests_are_not_cut() {
    let cells = "<td><font face=Arial size=2>v</font></td>".repeat(4);
    let report = format!(
        "<table>{}</table><p>END-MARKER</p>",
        format!("<tr>{cells}</tr>").repeat(2_600)
    );
    let digest = format!(
        "<ul>{}</ul><p>END-MARKER</p>",
        "<li><a href=\"https://a.example/x\">story</a> <b>new</b></li>".repeat(5_100)
    );
    let plain = format!(
        "<table>{}</table><p>END-MARKER</p>",
        format!("<tr>{}</tr>", "<td>v</td>".repeat(8)).repeat(5_600)
    );
    for html in [report, digest, plain] {
        for c in timed(5, &html) {
            assert!(!c.shortened);
            assert!(c.html.contains("END-MARKER"));
        }
    }
}

fn longest_marks(html: &str) -> usize {
    let (mut best, mut now) = (0, 0);
    for c in html.chars() {
        now = if ('\u{300}'..'\u{370}').contains(&c) {
            now + 1
        } else {
            0
        };
        best = best.max(now);
    }
    best
}

#[test]
fn escaping_is_linear_in_attribute_values_and_clones() {
    let amps = "&".repeat(1_040_000);
    let nbsp = "\u{a0}".repeat(500_000);
    let clones = |n: usize| {
        format!(
            "<p><b title=\"{}\"></p>{}",
            "&".repeat(n),
            "<p>x</p>".repeat(405)
        )
    };
    for html in [
        format!("<img alt=\"{amps}\">"),
        format!("<img alt=\"{nbsp}\">"),
        clones(20_000),
        clones(200_000),
    ] {
        for c in timed(5, &html) {
            assert!(c.shortened || c.html.len() < 4_000_000);
            assert!(c.html.len() < 6_000_000, "{}", c.html.len());
        }
    }
    let c = email(&clones(20_000));
    assert!(c.html.len() < 6_000_000, "{}", c.html.len());
}

#[test]
fn text_of_literal_elements_is_cut_in_pieces() {
    let amps = "&".repeat(400_000);
    for tag in [
        "textarea",
        "iframe",
        "noembed",
        "noframes",
        "noscript",
        "plaintext",
        "xmp",
    ] {
        let html = format!("<{tag}>{amps}</{tag}>");
        timed(5, &html);
    }
    let c = email(&format!("<xmp>{}</xmp>", "a".repeat(2000)));
    assert!(!c.html.contains("&lt;!--"), "{}", c.html);
    assert_eq!(c.html.matches('a').count(), 2000);
    // Each element's text is short and they follow one another.
    let many = "<textarea>&</textarea>".repeat(20_000);
    timed(5, &many);
}

#[test]
fn a_long_value_without_ampersands_stays_whole() {
    let alt = "x".repeat(100_000);
    let c = email(&format!("<img alt=\"{alt}\">"));
    assert!(c.html.contains(&alt));
    assert!(!c.shortened);
    let href = format!("https://a.example/?q={}", "y".repeat(50_000));
    let c = email(&format!("<a href=\"{href}\">l</a>"));
    assert_eq!(c.links[0].url, href);
    let c = email(&format!(
        "<a href=\"https://a.example/?{}\">l</a>",
        "a=b&".repeat(5_000)
    ));
    assert!(c.links.is_empty() && c.shortened);
}

#[test]
fn unclosed_formatting_elements_in_sloppy_mail_are_kept_whole() {
    let fonts: String = (0..200)
        .map(|i| format!("<font face=\"Arial\" size=\"2\">line {i}<br>"))
        .collect();
    let spans: String = (0..150)
        .map(|i| format!("<span style=\"color:red\"><font color=#333>row {i}<br>"))
        .collect();
    let bold: String = (0..200)
        .map(|i| format!("<b>Name:</b> x<br><b>Item {i}<br>"))
        .collect();
    for (n, body) in [fonts, spans, bold].into_iter().enumerate() {
        let html = format!("<div>{body}</div><p>END-MARKER</p>");
        for c in both(&html) {
            // 150 pairs nest deeper than the tree is written.
            assert!(n == 1 || !c.shortened);
            assert!(c.html.contains("END-MARKER"));
        }
        assert!(to_text(&html).contains("END-MARKER"));
    }
}

#[test]
fn link_addresses_keep_their_combining_marks() {
    let href = "https://a.example/\u{301}\u{302}\u{303}\u{304}?q=\u{301}";
    let c = fragment(&format!("<a href=\"{href}\">l</a>"));
    assert_eq!(c.links.len(), 1);
    assert_eq!(
        c.links[0].url,
        email(&format!("<a href=\"{href}\">l</a>")).links[0].url
    );
}

#[test]
fn text_flattened_into_a_table_cannot_move_marks_onto_the_line_before_it() {
    for depth in [250, 252, 253, 254, 255, 300] {
        let html = format!(
            "<span>a\u{301}\u{302}</span>{}<table>{}</table>",
            "<span>".repeat(depth),
            "<caption>b</caption><tr><td>\u{301}\u{302}</td></tr>".repeat(40)
        );
        let c = fragment(&html);
        assert!(longest_marks(&c.html) <= 2, "{depth}: {}", c.html);
    }
}

#[test]
fn a_fragment_written_again_is_the_same_string() {
    let foster = format!(
        "<span>a\u{301}</span>{}<table>{}</table>",
        "<span>".repeat(253),
        "<caption>b</caption><tr><td>\u{301}\u{302}</td></tr>".repeat(40)
    );
    let inputs = [
        foster,
        "<p>a&#x301;&#x302;&#x303;<b>e&#x301;</b></p><table><tr><td>x</td></tr></table>".into(),
        "<ul><li>one<li>two</ul><pre>x\n\ny</pre><textarea>&amp;<b></textarea><br>".into(),
        "a<table>b<tr>c<td>d</table><font>e<font>f".into(),
        "<img alt=\"a\u{301}\u{302}\u{303}\" src=\"data:image/png;base64,AAAA\"><p>&nbsp;x&lt;</p>"
            .into(),
    ];
    for html in inputs {
        let once = fragment(&html).html;
        let (twice, _) = super::bound::finish(&once);
        assert_eq!(once, twice);
        assert_eq!(fragment(&once).html, once);
    }
}

#[test]
fn a_style_past_the_depth_limit_is_dropped_with_its_text() {
    let html = format!(
        "{}<style>{}</style>END-MARKER",
        "<div>".repeat(257),
        "&".repeat(100_000)
    );
    let c = email(&html);
    assert!(c.shortened);
    assert!(!c.html.contains("&&&"), "{}", c.html.len());
    assert!(c.html.contains("END-MARKER"));
    let text = to_text(&html);
    assert!(!text.contains("&&&"));
    assert!(text.contains("END-MARKER"));
    let shallow = email("<style>p{color:red}</style><p>x</p>");
    assert!(shallow.html.contains("p{color:red}") || shallow.html.contains("color"));
}

#[test]
fn rebuilt_formatting_elements_keep_the_output_near_the_input() {
    let amp = format!(
        "<p><b title=\"{}\">{}<p>END-MARKER",
        "&".repeat(2_048),
        "<p>x".repeat(6_000)
    );
    let quotes = format!(
        "<p><b title='{}'>{}",
        "\"".repeat(900_000),
        "<p>x".repeat(200)
    );
    let lt = format!(
        "<p><b title=\"{}\">{}",
        "<".repeat(2_048),
        "<p>x".repeat(6_000)
    );
    for html in [amp, quotes, lt] {
        for c in [email(&html), fragment(&html)] {
            assert!(
                c.html.len() <= 4 * html.len() + (2 << 20),
                "{}",
                c.html.len()
            );
        }
        assert!(to_text(&html).len() <= 4 * html.len() + (2 << 20));
    }
}

#[test]
fn spacing_marks_are_not_counted() {
    let burmese = "<p>\u{1019}\u{103c}\u{1014}\u{103a}\u{1019}\u{102c} \
        \u{101c}\u{103b}\u{103e}\u{1031}\u{102c}\u{1037}\u{1005}\u{103b}\u{1031}</p>";
    for c in both(burmese) {
        assert!(c.html.contains('\u{1037}'), "{}", c.html);
        assert!(!c.shortened);
    }
}

#[test]
fn a_long_table_without_end_tags_is_not_shortened() {
    let rows: String = (0..30_000)
        .map(|k| format!("<tr><td>r{k}<td>c<td>d"))
        .collect();
    // The limits on work still apply; a loaded machine must not cut it short by the clock.
    let html = format!("<table>{rows}</table><p>END-MARKER");
    let c = run(
        &html,
        Mode::Email,
        Arc::default(),
        false,
        false,
        Budget::unlimited(),
    );
    assert!(!c.shortened);
    assert!(c.html.contains("END-MARKER"));
}

#[test]
fn a_long_srcset_with_costly_characters_is_dropped_not_cut() {
    let html = format!(
        "<img srcset=\"data:image/png;base64,{} 1x, http://x.example/a.png?a&amp;b 2x\">",
        "A".repeat(9_000) + "\u{a0}"
    );
    for c in both(&html) {
        assert!(!c.html.contains("srcset"), "{}", c.html);
        assert!(c.shortened);
    }
}

#[test]
fn a_srcset_over_two_kilobytes_still_shows_its_remote_candidate() {
    let html = format!(
        "<img srcset=\"data:image/png;base64,{}\u{a0} 1x, http://x.example/a.png?a&amp;b 2x\">",
        "A".repeat(2_100)
    );
    for c in both(&html) {
        assert_eq!(c.remote_images, 1, "{}", c.html);
    }
}

#[test]
fn a_text_cut_by_the_output_limit_is_reported() {
    let rebuilt = format!(
        "<p><font color=\"{}\">a{}<p>{}END-MARKER",
        "&".repeat(2_040),
        "<p>a".repeat(100),
        "&".repeat(150_000)
    );
    let long = format!("{}END-MARKER", "&".repeat(1_040_000));
    for html in [rebuilt, long] {
        for c in [email(&html), fragment(&html)] {
            assert!(c.shortened || c.html.contains("END-MARKER"));
        }
    }
}

#[test]
fn a_dropped_srcset_counts_nothing() {
    let html = format!(
        "<img srcset=\"data:image/png;base64,{}\u{a0} 1x, http://x.example/a.png 2x\">",
        "A".repeat(9_000)
    );
    for c in both(&html) {
        assert_eq!(c.remote_images, 0, "{}", c.html);
        assert!(!c.html.contains("srcset") && c.shortened);
    }
}

#[test]
fn a_style_value_written_by_the_css_pass_is_not_cut_again() {
    let family = "&quot;".repeat(1_100);
    let html = format!("<p style=\"font-family:'{family}'\">a</p>");
    let c = fragment(&html);
    assert!(!c.shortened, "{}", c.html);
}

#[test]
fn a_long_escaped_style_value_is_cut_by_the_first_pass() {
    let html = format!(
        "<p style=\"font-family:'{}'\">a</p>",
        r"\b0".repeat(349_000)
    );
    let start = std::time::Instant::now();
    for c in both(&html) {
        assert!(c.html.len() < 10_000, "{}", c.html.len());
    }
    assert!(start.elapsed().as_secs_f32() < 1.0);
}

#[test]
fn real_text_comes_through_unchanged() {
    let nfd = icu_normalizer::DecomposingNormalizer::new_nfd();
    let mut lines: Vec<String> = include_str!("testdata/real_text.txt")
        .lines()
        .map(String::from)
        .collect();
    let viet = lines.iter().find(|l| l.starts_with("Tiếng")).unwrap();
    let decomposed = nfd.normalize(viet).into_owned();
    assert_ne!(&decomposed, viet);
    lines.push(decomposed);
    for line in lines {
        for size in ["", " style=\"font-size:32px\""] {
            let html = format!("<p><span{size}>{line}</span></p>");
            for c in both(&html) {
                assert_eq!(c.html, html);
                assert!(!c.shortened, "{line}");
            }
        }
    }
}

#[test]
fn a_dropped_remote_img_src_counts_nothing() {
    let html = format!(
        "<img src=\"http://a.example/?q={}\">",
        "&amp;".repeat(5_000)
    );
    for c in both(&html) {
        assert_eq!(c.remote_images, 1);
    }
}

#[test]
fn decomposed_greek_and_lithuanian_keep_their_marks() {
    for text in [
        "\u{3c9}\u{314}\u{342}\u{345}",
        "\u{3b7}\u{313}\u{342}\u{345}",
        "v\u{12f}\u{307}\u{303}s",
        "a\u{303}\u{330}\u{301}",
        "a\u{365}\u{35c}\u{362}",
    ] {
        let html = format!("<p>{text}</p>");
        for c in both(&html) {
            assert_eq!(c.html, html);
            assert!(!c.shortened);
        }
    }
}

#[test]
fn gurung_khema_vowel_signs_keep_their_marks() {
    for sign in ['\u{16121}', '\u{16126}', '\u{16127}', '\u{16128}'] {
        let html = format!("<p>\u{16100}{sign}</p>");
        for c in both(&html) {
            assert_eq!(c.html, html, "{sign:?}");
            assert!(!c.shortened);
        }
    }
}

fn is_mark_or_spacing(c: char) -> bool {
    use unicode_general_category::{get_general_category, GeneralCategory as G};
    matches!(
        get_general_category(c),
        G::NonspacingMark | G::SpacingMark | G::EnclosingMark
    )
}

#[test]
fn every_mark_alone_on_a_letter_of_its_script_comes_through() {
    use unicode_general_category::{get_general_category, GeneralCategory as G};
    use unicode_script::{Script, UnicodeScript};
    let mut bases = std::collections::HashMap::new();
    for c in (0..0x11_0000).filter_map(char::from_u32) {
        if matches!(
            get_general_category(c),
            G::OtherLetter | G::UppercaseLetter | G::LowercaseLetter | G::ModifierLetter
        ) {
            bases.entry(c.script()).or_insert(c);
        }
    }
    let mut bad = Vec::new();
    for c in (0..0x11_0000).filter_map(char::from_u32) {
        if !is_mark_or_spacing(c) {
            continue;
        }
        let base = match c.script() {
            Script::Inherited | Script::Common | Script::Unknown => 'a',
            s => bases.get(&s).copied().unwrap_or('a'),
        };
        let html = format!("<p>{base}{c}</p>");
        if fragment(&html).html != html || email(&html).html != html {
            bad.push(format!("U+{:04X} on U+{:04X}", c as u32, base as u32));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn every_precomposed_letter_alone_comes_through() {
    use unicode_general_category::{get_general_category, GeneralCategory as G};
    let nfd = icu_normalizer::DecomposingNormalizer::new_nfd();
    let mut bad = Vec::new();
    let mut buf = [0; 4];
    for c in (0xc0..0x11_0000).filter_map(char::from_u32) {
        if !matches!(
            get_general_category(c),
            G::OtherLetter | G::UppercaseLetter | G::LowercaseLetter | G::ModifierLetter
        ) || nfd.normalize(c.encode_utf8(&mut buf)).chars().count() == 1
        {
            continue;
        }
        let html = format!("<p>{c}</p>");
        if fragment(&html).html != html {
            bad.push(format!("U+{:04X}", c as u32));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn a_stacked_letter_keeps_the_marks_of_its_own() {
    // Khmer coeng ro and a vowel sign, Myanmar kinzi with a virama stack
    for text in [
        "\u{1798}\u{17d2}\u{178f}\u{17d2}\u{179a}\u{17b8}",
        "\u{1019}\u{1039}\u{1019}\u{1031}",
    ] {
        let html = format!("<p>{text}</p>");
        assert_eq!(fragment(&html).html, html);
    }
}

#[test]
fn a_vowel_sign_after_a_four_letter_stack_stays() {
    for text in [
        "\u{c15}\u{c3e}\u{c30}\u{c4d}\u{c24}\u{c4d}\u{c38}\u{c4d}\u{c28}\u{c4d}\u{c2f}\u{c47}\u{c28}",
        "\u{c95}\u{cbe}\u{cb0}\u{ccd}\u{ca4}\u{ccd}\u{cb8}\u{ccd}\u{ca8}\u{ccd}\u{caf}\u{cc7}\u{ca8}",
        "\u{c15}\u{c3e}\u{c30}\u{c4d}\u{c24}\u{c4d}\u{c38}\u{c4d}\u{c28}\u{c4d}\u{c2f}\u{c3e}\u{c24}\u{c4d}",
    ] {
        let html = format!("<p>{text}</p>");
        let c = fragment(&html);
        assert_eq!(c.html, html);
        assert!(!c.shortened);
    }
}

#[test]
fn indopak_sukun_keeps_the_marks_that_go_with_it() {
    // 2:27 iqlab meem, 2:19 madd, 2:7 waqf sign after a zero width space
    for text in [
        "\u{645}\u{650}\u{646}\u{6e1}\u{6e2}",
        "\u{649}\u{6e1}\u{6e4}",
        "\u{648}\u{6e1}\u{6e4}",
        "\u{645}\u{6e1}\u{200b}\u{615}",
    ] {
        let html = format!("<p>{text}</p>");
        let c = fragment(&html);
        assert_eq!(c.html, html);
        assert!(!c.shortened);
    }
}

#[test]
fn the_kalachakra_monogram_comes_through() {
    for text in [
        "\u{f67}\u{f90}\u{fb5}\u{fa8}\u{fb3}\u{fba}\u{fbc}\u{fbb}\u{f7e}",
        "\u{f67}\u{f90}\u{fb5}\u{fa8}\u{fb3}\u{fba}\u{fbc}\u{fbb}\u{f83}",
        "\u{f67}\u{f90}\u{fb5}\u{fa8}\u{fb3}\u{fad}\u{fb2}\u{fb1}\u{f71}\u{f7e}",
    ] {
        let html = format!("<p><span style=\"font-size:32px\">{text}</span></p>");
        let c = fragment(&html);
        assert_eq!(c.html, html, "{text:?}");
        assert!(!c.shortened, "{text:?}");
    }
}

#[test]
fn a_byte_order_mark_at_a_chunk_start_stays() {
    for at in [60, 61, 62, 63, 64] {
        let html = format!("<p>{}\u{feff}z</p>", "a".repeat(at - 3));
        let c = fragment(&html);
        assert_eq!(c.html, html, "{at}");
        assert!(!c.shortened);
    }
    let html = format!("<p>{}&lt;\u{feff}b&gt;shown as text</p>", "a".repeat(57));
    let c = fragment(&html);
    assert_eq!(c.html, html);
    let email = format!(
        "<p>{}<\u{feff}img src=http://x.test/a.png>tail",
        "a".repeat(60)
    );
    for c in both(&email) {
        assert_eq!(c.remote_images, 0);
        assert!(!c.html.contains("<img"));
    }
}

#[test]
fn the_marchen_marks_are_marchens_own() {
    // sgru and sgrung, with a Marchen letter and its subjoined letters and vowel signs
    let sgrung = "\u{11c8d}\u{11c94}\u{11caa}\u{11cb2}\u{11cb5}";
    let html = format!("<p><span style=\"font-size:32px\">{sgrung}</span></p>");
    assert_eq!(fragment(&html).html, html);
}

#[test]
fn indopak_waqf_signs_come_through_in_pairs_and_threes() {
    for text in [
        "\u{628}\u{64e}\u{6db}\u{6da}\u{6d6}",
        "\u{628}\u{6db}\u{6da}",
        "\u{628}\u{6d6}\u{6da}",
    ] {
        let html = format!("<p>{text}</p>");
        assert_eq!(fragment(&html).html, html);
    }
}

#[test]
fn text_mail_keeps_its_lines_and_links_web_addresses() {
    let c = clean(
        &text_to_html(
            "a <b> & c
See https://x.example/a?b=1&c=2, or (http://y.example).
https://
http://",
        ),
        Mode::Email,
        Arc::default(),
    );
    let urls: Vec<_> = c.links.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(urls, ["https://x.example/a?b=1&c=2", "http://y.example/"]);
    assert!(c.links.iter().all(|l| !l.mismatch));
    assert!(
        c.html.contains(
            "a &lt;b&gt; &amp; c
See"
        ),
        "{}",
        c.html
    );
    assert!(c.html.contains("white-space:pre-wrap"), "{}", c.html);
}

#[test]
fn text_mail_with_many_addresses_is_made_in_one_pass() {
    for part in ["https://a ", "http://b ", "http http https "] {
        let text = part.repeat(4_000_000 / part.len());
        let start = std::time::Instant::now();
        let html = text_to_html(&text);
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
        assert!(html.matches("<a href").count() <= 2000);
        let c = clean(&html, Mode::Email, Arc::default());
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
        assert!(c.links.len() <= 2000);
    }
}

#[test]
fn only_the_pictures_the_page_shows_are_reported_as_used() {
    let data = "data:image/png;base64,AAAA".to_string();
    let mut cids = HashMap::new();
    for n in 0..5000 {
        cids.insert(format!("p{n}@x"), data.clone());
    }
    let shown: String = (0..5000)
        .step_by(2)
        .map(|n| format!("<img src=\"cid:P{n}@x\">"))
        .collect();
    let start = std::time::Instant::now();
    let c = clean(&shown, Mode::Email, Arc::new(cids));
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    assert_eq!(c.cids_used.len(), 2500);
    assert!(c.cids_used.contains("p0@x") && !c.cids_used.contains("p1@x"));
}

#[test]
fn modern_assyrian_marks_below_a_syriac_letter_are_kept() {
    let span = |text: &str| format!("<p><span style=\"font-size:32px\">{text}</span></p>");
    for text in [
        "\u{710}\u{735}\u{72c}\u{324}\u{735}\u{710}",
        "\u{717}\u{324}\u{718}",
        "\u{726}\u{32e}",
        "\u{71f}\u{324}",
        "\u{71f}\u{1dfa}",
        "\u{71f}\u{650}",
        "\u{71f}\u{325}",
        "\u{71f}\u{32d}",
        "\u{71f}\u{64d}",
        "\u{71f}\u{655}",
        "\u{718}\u{324}",
        "\u{72c}\u{324}",
    ] {
        let html = span(text);
        let c = fragment(&html);
        assert_eq!(c.html, html, "{text:?}");
        assert!(!c.shortened, "{text:?}");
    }
}

fn combining(n: usize) -> String {
    "\u{301}".repeat(n)
}

fn grave_run(n: usize) -> String {
    (0..n)
        .map(|k| ['\u{300}', '\u{301}', '\u{302}', '\u{303}'][k % 4])
        .collect()
}

#[test]
fn thirty_marks_on_a_letter_stay_and_the_thirty_first_goes() {
    let kept = format!("<p>a{}</p>", grave_run(30));
    for c in both(&kept) {
        assert_eq!(c.html, kept);
        assert!(!c.shortened);
    }
    let c = fragment(&format!("<p>a{}</p>", grave_run(31)));
    assert_eq!(c.html, kept);
    assert!(c.shortened);
    let c = fragment(&format!("<p>a{}b</p>", grave_run(500)));
    assert_eq!(c.html, format!("<p>a{}b</p>", grave_run(30)));
    assert!(c.shortened);
}

#[test]
fn a_new_letter_starts_a_new_count_of_marks() {
    let html = format!("<p>a{}b{}</p>", grave_run(30), grave_run(30));
    let c = fragment(&html);
    assert_eq!(c.html, html);
    assert!(!c.shortened);
}

#[test]
fn marks_are_counted_in_document_order_across_elements() {
    let html = format!("<p>a{}<b></b><i>{}</i></p>", grave_run(20), combining(20));
    let c = fragment(&html);
    assert_eq!(marks_in(&c.html), 30, "{}", c.html);
    assert!(c.shortened);
}

#[test]
fn a_precomposed_letter_counts_its_marks_after_decomposition() {
    let c = fragment(&format!("<p>\u{1ea4}{}</p>", combining(29)));
    assert_eq!(marks_in(&c.html), 28, "{}", c.html);
    assert!(c.shortened);
}

#[test]
fn invisible_characters_do_not_start_a_new_run_of_marks() {
    for gap in ["\u{200d}", "\u{200c}", "\u{2060}", "\u{ad}", "\u{fe0f}"] {
        let html = format!("<p>a{}</p>", format!("\u{301}\u{302}{gap}").repeat(40));
        let c = fragment(&html);
        assert_eq!(marks_in(&c.html), 30, "{gap:?}");
        assert!(c.shortened, "{gap:?}");
    }
}

#[test]
fn default_ignorable_characters_between_marks_do_not_reset_the_count() {
    for gap in [
        "\u{34f}", "\u{180b}", "\u{180d}", "\u{115f}", "\u{3164}", "\u{ffa0}",
    ] {
        let html = format!("<p>a{}</p>", format!("\u{301}{gap}").repeat(100));
        let c = fragment(&html);
        assert_eq!(c.html.matches('\u{301}').count(), 30, "{gap:?}");
        assert!(c.shortened, "{gap:?}");
    }
}

#[test]
fn class_zero_nonspacing_marks_count_toward_the_cap() {
    let thai = "\u{e31}\u{e34}\u{e35}\u{e36}\u{e37}\u{e47}";
    let html = format!("<p>\u{e01}{}</p>", thai.repeat(20));
    let c = fragment(&html);
    let kept = c
        .html
        .chars()
        .filter(|c| ('\u{e31}'..='\u{e47}').contains(c))
        .count();
    assert_eq!(kept, 30, "{}", c.html);
    assert!(c.shortened);
    let short = format!("<p>\u{e01}{}</p>", thai.repeat(5));
    assert_eq!(fragment(&short).html, short);
}

#[test]
fn marks_in_attribute_values_are_capped_the_same_way() {
    let c = fragment(&format!("<p title=\"a{}\">x</p>", grave_run(100)));
    assert_eq!(marks_in(&c.html), 30, "{}", c.html);
    assert!(c.shortened);
}

fn allowed(html: &str) -> Cleaned {
    clean_email(html, Arc::default(), true, false)
}

#[test]
fn an_allowed_background_picture_counts_as_the_email_s_own_colours() {
    for html in [
        "<table background=\"https://a.example/p.jpg\"><tr><td>x</td></tr></table>",
        "<p style=\"background-image:url(https://a.example/p.jpg)\">x</p>",
        "<style>td { background-image: url(https://a.example/p.jpg) }</style><table><tr><td>x</td></tr></table>",
    ] {
        assert!(allowed(html).own_colours, "{html}");
        assert!(!email(html).own_colours, "{html}");
    }
    assert!(!allowed("<img src=\"https://a.example/p.png\" alt=\"i\">").own_colours);
}

#[test]
fn allowed_images_stay_in_image_positions() {
    let html = "<img src=\"HTTP://a.example/p.png?x=1&amp;y=2\" alt=\"i\">\
                <img srcset=\"https://b.example/s.png 2x, //c.example/r.png 1x, data:image/gif;base64,R0lGOD 3x, \
                https://d.example/w.png 640w, https://e.example/bad.png wide, ftp://f.example/x.png\">\
                <table><tr><td background=\"https://g.example/bg.png\">cell</td></tr></table>\
                <p style=\"background-image:url('https://h.example/a.png');color:#222\">t</p>\
                <p style=\"background:#fff url(https://i.example/b.png) no-repeat\">t</p>\
                <p style=\"list-style-image:url(https://j.example/l.png)\">t</p>\
                <style>.k{background:url(\"https://k.example/s.png\")}@media print{.k{border-image:url(https://l.example/b.png) 30}}</style>";
    let c = allowed(html);
    assert_eq!(
        c.image_addresses,
        [
            // Style blocks are written ahead of the body.
            "https://k.example/s.png",
            "https://l.example/b.png",
            "https://a.example/p.png?x=1&y=2",
            "https://b.example/s.png",
            "https://c.example/r.png",
            "https://d.example/w.png",
            "https://g.example/bg.png",
            "https://h.example/a.png",
            "https://i.example/b.png",
            "https://j.example/l.png",
        ]
    );
    for kept in [
        "src=\"https://a.example/p.png?x=1&amp;y=2\"",
        "srcset=\"https://b.example/s.png 2x, https://c.example/r.png 1x, https://d.example/w.png 640w\"",
        "background=\"https://g.example/bg.png\"",
        "url(&quot;https://h.example/a.png&quot;)",
        "url(https://i.example/b.png)",
        "url(https://j.example/l.png)",
        "url(\"https://k.example/s.png\")",
        "url(https://l.example/b.png)",
    ] {
        assert!(c.html.contains(kept), "{kept} in {}", c.html);
    }
    for gone in ["e.example", "f.example", "base64"] {
        assert!(!c.html.contains(gone), "{gone} in {}", c.html);
    }

    // The same email without the flag lists the same addresses and keeps none of them.
    let off = email(html);
    assert_eq!(off.image_addresses, c.image_addresses);
    assert_eq!(off.remote_images, c.remote_images);
    assert!(!off.html.contains("example"), "{}", off.html);
}

#[test]
fn only_http_and_https_addresses_are_allowed_as_images() {
    for src in [
        "ftp://a.example/p.png",
        "file:///c:/p.png",
        "javascript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "https:a.example/p.png",
        "http:///",
        "https://user:pw@a.example/p.png",
        "/p.png",
        "p.png",
        "http://127.0.0.1:11434/p.png",
        "http://127.1/p.png",
        "http://2130706433/p.png",
        "https://192.168.1.1/reboot.cgi?x=1",
        "https://10.0.0.5/p.png",
        "https://172.16.0.1/p.png",
        "http://169.254.169.254/p.png",
        "https://100.64.0.1/p.png",
        "http://198.18.0.1/p.png",
        "http://198.19.255.254/p.png",
        "http://192.0.0.8/p.png",
        "http://240.0.0.1/p.png",
        "http://255.255.255.255/p.png",
        "http://[64:ff9b:1::1]/p.png",
        "http://[64:ff9b:1:ffff::1]/p.png",
        "http://0.0.0.0/p.png",
        "http://224.0.0.1/p.png",
        "http://[::1]:1234/p.png",
        "http://[::]/p.png",
        "http://[fd00::1]/p.png",
        "http://[fe80::1]/p.png",
        "http://[ff02::1]/p.png",
        "http://[::ffff:192.168.1.1]/p.png",
        "http://[64:ff9b::c0a8:101]/p.png",
        "http://[::c0a8:101]/p.png",
        "http://[2002:c0a8:101::1]/p.png",
        "http://localhost/p.png",
        "http://localhost./p.png",
        "http://a.localhost/p.png",
        "http://printer/p.png",
        "http://nas.local/p.png",
        "http://router.lan/p.png",
        "http://app.internal/p.png",
        "http://wiki.intranet/p.png",
        "http://hub.home.arpa/p.png",
        "http://tv.home/p.png",
        "http://box.localdomain/p.png",
    ] {
        let c = allowed(&format!("<img src=\"{src}\"><td background=\"{src}\">"));
        assert!(!c.html.contains("src"), "{src}: {}", c.html);
        assert!(!c.html.contains("background"), "{src}: {}", c.html);
        assert!(c.image_addresses.is_empty(), "{src}");
    }
    let c = allowed(
        "<img srcset=\"http://127.0.0.1/a.png 1x, http://10.0.0.1/b.png 2x\">\
         <div style=\"background:url(http://192.168.0.1/c.png)\">",
    );
    assert!(c.image_addresses.is_empty(), "{:?}", c.image_addresses);
    assert!(
        !c.html.contains("srcset") && !c.html.contains("192.168"),
        "{}",
        c.html
    );
    let c = allowed("<img src=\"https://8.8.8.8/p.png\"><img src=\"https://172.32.0.1/p.png\">");
    assert_eq!(c.image_addresses.len(), 2);
    let c = allowed("<img src=\"//a.example/p.png\"><table><tr><td background=\"//b.example/q.png\">x</td></tr></table>");
    assert_eq!(
        c.image_addresses,
        ["https://a.example/p.png", "https://b.example/q.png"]
    );
    let c = allowed("<img src=\"http://[64:ff9b::808:808]/p.png\">");
    assert_eq!(c.image_addresses.len(), 1);
    let c = allowed(
        "<img src=\"data:image/png;base64,AAAA\"><img srcset=\"data:image/png;base64,AAAA 1x\">",
    );
    assert!(
        c.html.contains("src=\"data:image/png;base64,AAAA\""),
        "{}",
        c.html
    );
    assert!(!c.html.contains("srcset"), "{}", c.html);
    assert!(c.image_addresses.is_empty());
}

#[test]
fn allowing_images_brings_nothing_else_back() {
    let blocked = "<script src=\"https://a.example/s.js\"></script>\
        <iframe src=\"https://a.example/f\"></iframe><embed src=\"https://a.example/e\">\
        <object data=\"https://a.example/o\"></object><link rel=\"stylesheet\" href=\"https://a.example/c.css\">\
        <base href=\"https://a.example/\"><meta http-equiv=\"refresh\" content=\"0;url=https://a.example/\">\
        <form action=\"https://a.example/post\"><input type=\"image\" src=\"https://a.example/i.png\"></form>\
        <video src=\"https://a.example/v\" poster=\"https://a.example/p.png\"><source src=\"https://a.example/v2\"></video>\
        <audio src=\"https://a.example/a\"></audio>\
        <picture><source srcset=\"https://a.example/s.png\"><img longdesc=\"https://a.example/d\" lowsrc=\"https://a.example/l.png\"></picture>\
        <svg><image href=\"https://a.example/x.png\"></image><use href=\"https://a.example/u.svg#a\"></use></svg>\
        <style>@import url(https://a.example/i.css);@font-face{font-family:f;src:url(https://a.example/f.woff)}\
        p{cursor:url(https://a.example/c.cur),auto}q{content:url(https://a.example/c.png)}\
        r{mask-image:url(https://a.example/m.png)}s{filter:url(https://a.example/f.svg#x)}\
        t{background:image-set(url(https://a.example/1.png) 1x)}u{--x:url(https://a.example/v.png)}\
        v{behavior:url(https://a.example/b.htc)}w{background-image:cross-fade(url(https://a.example/c.png),url(https://a.example/d.png))}</style>\
        <p style=\"cursor:url(https://a.example/c.cur),auto;mask:url(https://a.example/m.png);\
        background:image(https://a.example/x.png);background:-webkit-image-set(url(https://a.example/y.png) 1x)\">t</p>\
        <a href=\"https://a.example/p\" target=\"_blank\">link</a>";
    let on = allowed(blocked);
    let off = email(blocked);
    assert_eq!(on.html, off.html);
    assert_eq!(on.links.len(), off.links.len());
    assert!(on.image_addresses.is_empty(), "{:?}", on.image_addresses);
    for gone in [
        "script",
        "iframe",
        "embed",
        "object",
        "stylesheet",
        "base",
        "refresh",
        "action",
        "poster",
        "@import",
        "font-face",
        "cursor",
        "mask",
        "filter",
        "behavior",
        "image-set",
        "cross-fade",
        "target",
    ] {
        assert!(!on.html.contains(gone), "{gone} in {}", on.html);
    }
}

#[test]
fn the_flag_does_not_reach_pasted_or_quoted_html() {
    let html = "<img src=\"https://a.example/p.png\" srcset=\"https://a.example/q.png 2x\">\
                <p style=\"background:url(https://a.example/b.png)\">t</p>";
    let c = run(
        html,
        Mode::Fragment,
        Arc::default(),
        true,
        false,
        Budget::new(),
    );
    assert!(!c.html.contains("example"), "{}", c.html);
}

#[test]
fn an_address_is_listed_once() {
    let c = allowed("<img src=\"https://a.example/p.png\"><img src=\"https://a.example/p.png\"><img srcset=\"https://a.example/p.png 1x\">");
    assert_eq!(c.image_addresses, ["https://a.example/p.png"]);
    assert_eq!(c.remote_images, 3);
}

#[test]
fn an_image_that_cannot_load_is_not_counted() {
    for src in [
        "http://printer/p.png",
        "https://nas.local/p.png",
        "http://192.168.1.1/p.png",
        "http://localhost/p.png",
    ] {
        let html = format!(
            "<img src=\"{src}\"><td background=\"{src}\"><p style=\"background:url({src})\">"
        );
        for c in [email(&html), allowed(&html)] {
            assert_eq!((c.remote_images, c.trackers), (0, 0), "{src}");
            assert!(c.image_addresses.is_empty(), "{src}");
        }
    }
    let c = email("<img src=\"http://printer/p.png\" srcset=\"http://nas.local/a.png 2x\"><img src=\"https://a.example/p.png\">");
    assert_eq!(c.remote_images, 1);
}

#[test]
fn plain_http_images_are_upgraded_to_https() {
    let html = "<img src=\"http://a.example/p.png\" srcset=\"http://b.example/s.png 2x\">\
                <table><tr><td background=\"http://c.example/bg.png\">x</td></tr></table>\
                <p style=\"background:url(http://d.example/a.png)\">t</p>\
                <p style=\"list-style-image:url('http://e.example:8080/l.png')\">t</p>\
                <style>.k{background:url( http://f.example/s.png )}</style>";
    let c = allowed(html);
    assert!(!c.html.contains("http://"), "{}", c.html);
    for kept in [
        "src=\"https://a.example/p.png\"",
        "srcset=\"https://b.example/s.png 2x\"",
        "background=\"https://c.example/bg.png\"",
        "url(https://d.example/a.png)",
        "https://e.example:8080/l.png",
        "url(https://f.example/s.png)",
    ] {
        assert!(c.html.contains(kept), "{kept} in {}", c.html);
    }
    assert_eq!(c.image_addresses.len(), 6);
    assert!(c.image_addresses.iter().all(|a| a.starts_with("https://")));
}

#[test]
fn tracking_pixels_are_dropped_counted_and_never_listed() {
    let pixels = [
        "<img src=\"http://t.example/a.gif\" width=\"1\" height=\"1\">",
        "<img src=\"https://t.example/a.gif\" width=\"0\">",
        "<img src=\"https://t.example/a.gif\" height=\"1px\">",
        "<img src=\"https://t.example/a.gif\" style=\"width:1px;height:auto\">",
        "<img src=\"https://t.example/a.gif\" style=\"width:0em\">",
        "<img src=\"https://t.example/a.gif\" style=\"height:0%\">",
        "<img src=\"https://t.example/a.gif\" style=\"HEIGHT: 0 !important\">",
        "<img src=\"https://t.example/a.gif\" style=\"display:none\">",
        "<img src=\"https://t.example/a.gif\" style=\"visibility:hidden\">",
        "<img src=\"https://t.example/a.gif\" style=\"opacity:0\">",
        "<img width=\"1\" src=\"https://t.example/a.gif\" alt=\"x\">",
        "<img srcset=\"https://t.example/a.gif 1x\" width=\"1\">",
        "<img src=\"https://t.example/a.gif\" style=\"disp\\lay:none\">",
        "<img src=\"https://t.example/a.gif\" style=\"display:\\6e one\">",
        "<img src=\"https://t.example/a.gif\" style=\"visibility:hidd\\65n\">",
        "<img src=\"https://t.example/a.gif\" style=\"\\77 idth:1\\70 x\">",
        "<img src=\"https://t.example/a.gif\" style=\"color:red;/* ; */display/**/:none\">",
        "<img src=\"//t.example/a.gif\" width=\"1\">",
        "<img src=\"https://t.example/a.gif\" width=\"1x\" height=\"1x\">",
        "<img src=\"https://t.example/a.gif\" width=\"1;\">",
        "<img src=\"https://t.example/a.gif\" height=\" 0.5abc\">",
        "<img src=\"https://t.example/a.gif\" width=\"1\" style=\"background:url(https://t.example/b.gif)\">",
    ];
    let picture = "<img src=\"https://a.example/p.png\" width=\"600\">";
    for pixel in pixels {
        let html = format!("{picture}{pixel}");
        for c in [email(&html), allowed(&html)] {
            assert_eq!(c.trackers, 1, "{pixel}");
            assert_eq!(c.remote_images, 1, "{pixel}");
            assert_eq!(c.image_addresses, ["https://a.example/p.png"], "{pixel}");
            assert!(!c.html.contains("t.example"), "{pixel}: {}", c.html);
            assert!(!c.html.contains("data-tracker"), "{pixel}: {}", c.html);
        }
    }
    // Pictures of a real size, a pixel inside the email and a marker written by the sender.
    let c = allowed(
        "<img src=\"https://a.example/a.png\" width=\"2\" height=\"600\">\
         <img src=\"https://a.example/b.png\" width=\"50%\" style=\"opacity:0.5;width:100px\">\
         <img src=\"data:image/png;base64,AAAA\" width=\"1\" height=\"1\">\
         <img src=\"https://a.example/c.png\" data-tracker=\"\">",
    );
    assert_eq!(c.trackers, 0);
    assert_eq!(c.remote_images, 3);
    assert_eq!(c.image_addresses.len(), 3);
    assert!(c.html.contains("data:image/png"), "{}", c.html);
    // A size that does not start with a digit is no size, as HTML reads it.
    let c = allowed("<img src=\"https://a.example/d.png\" width=\".5\" height=\"-1\">");
    assert_eq!((c.trackers, c.remote_images), (0, 1));
    // A pixel on the reader's own network is no tracker and no image.
    let c = allowed("<img src=\"http://192.168.1.1/a.gif\" width=\"1\" height=\"1\">");
    assert_eq!((c.trackers, c.remote_images), (0, 0));
}

#[test]
fn images_carry_no_loading_attribute() {
    let c = allowed(
        "<img src=\"https://a.example/a.png\" loading=\"lazy\" alt=\"a\">\
         <img src=\"https://a.example/b.png\" LOADING=eager>",
    );
    assert_eq!(c.remote_images, 2);
    assert!(!c.html.contains("loading"), "{}", c.html);
}

#[test]
fn a_cut_image_address_is_not_listed_or_kept() {
    let long = format!("https://a.example/t?{}", "a=1&".repeat(3_000));
    let c = allowed(&format!(
        "<img src=\"{long}\"><img srcset=\"{long} 2x\"><img src=\"https://b.example/p.png\">"
    ));
    assert_eq!(c.image_addresses, ["https://b.example/p.png"]);
    assert!(!c.html.contains("dropped.invalid"), "{}", c.html);
    let c = allowed(&format!(
        "<table><tr><td background=\"{long}\">x</td></tr></table>         <p style=\"color:red;background:url({long})\">y</p>         <p style=\"color:blue;background:url(https://b.example/p.png)\">z</p>"
    ));
    assert_eq!(c.image_addresses, ["https://b.example/p.png"]);
    assert!(!c.html.contains("dropped.invalid"), "{}", c.html);
    assert!(!c.html.contains("a.example"), "{}", c.html);
    assert!(c.html.contains("color:red"), "{}", c.html);
}

#[test]
fn the_count_is_the_number_of_addresses_listed() {
    let shapes = [
        "<img src=\"{}\">",
        "<table><tr><td background=\"{}\">x</td></tr></table>",
        "<p style=\"background:url({})\">x</p>",
        "<style>p{background:url('{}')}</style><p>x</p>",
    ];
    let good = [
        "//a.example/p.png",
        "http://a.example/p.png",
        "https://a.example/p.png",
    ];
    let refused = [
        "https:a.example/p.png",
        "https://user:pw@a.example/p.png",
        "http://192.168.1.1/p.png",
        "http://localhost/p.png",
        "http://[64:ff9b::c0a8:101]/p.png",
    ];
    for (src, listed) in good
        .iter()
        .map(|s| (s, 1))
        .chain(refused.iter().map(|s| (s, 0)))
    {
        for shape in shapes {
            let html = shape.replace("{}", src);
            for c in [email(&html), allowed(&html)] {
                assert_eq!(c.image_addresses.len(), listed, "{html}");
                assert_eq!(c.remote_images as usize, listed, "{html}");
            }
        }
    }
    let c = email(
        "<p style=\"background:url(https://a.example/x),url(http://192.168.1.1/y)\">x</p>         <style>p{background:url(https://a.example/x),url(https:b.example/y)}</style>",
    );
    assert_eq!(
        (c.remote_images, c.image_addresses.len()),
        (0, 0),
        "{}",
        c.html
    );
    assert!(
        !c.html.contains("example") && !c.html.contains("192.168"),
        "{}",
        c.html
    );
    // Addresses that cannot load when images are allowed are not counted either.
    for html in [
        "<p style=\"cursor:url(https://a.example/c.cur),auto\">x</p>",
        "<img srcset=\"https://a.example/x.png wide\">",
        "<p style=\"background:image-set(url(https://a.example/x.png) 1x)\">x</p>",
        "<style>p{content:url(https://a.example/c.png)}q{mask:url(https://a.example/m.png)}r{filter:url(https://a.example/f.svg#x)}</style><p>x</p>",
        "<p style=\"background-image:cross-fade(url(https://a.example/c.png),url(https://a.example/d.png))\">x</p>",
    ] {
        for c in [email(html), allowed(html)] {
            assert_eq!((c.remote_images, c.image_addresses.len()), (0, 0), "{html}");
        }
    }
    let c = allowed("<img srcset=\"https://a.example/x.png 2x\">");
    assert_eq!((c.remote_images, c.image_addresses.len()), (1, 1));
}

#[test]
fn a_style_of_comments_does_not_hold_the_tracker_check() {
    let style = "/**/".repeat(2_000_000);
    let html = format!("<p>x</p><img src=\"https://a.example/x.png\" style=\"{style}\">");
    let start = std::time::Instant::now();
    let c = allowed(&html);
    assert!(c.html.contains("<p>x</p>"));
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn only_the_first_256_sources_are_listed_and_the_rest_are_not_kept() {
    let mut html = String::new();
    for i in 0..300 {
        html.push_str(&format!("<img src=\"https://h{i}.example/p.png\">"));
    }
    html.push_str("<img src=\"https://h0.example/again.png\"><div style=\"background:url(https://h299.example/b.png)\">x</div>");
    let c = allowed(&html);
    let hosts: HashSet<_> = c
        .image_addresses
        .iter()
        .map(|a| a.split('/').nth(2).unwrap().to_string())
        .collect();
    assert_eq!(hosts.len(), 256);
    assert!(c
        .image_addresses
        .contains(&"https://h0.example/again.png".to_string()));
    assert_eq!(c.image_addresses.len(), 257);
    assert_eq!(c.html.matches("<img").count(), 301);
    assert_eq!(c.html.matches("src=").count(), 257);
    assert!(!c.html.contains("h299.example"), "{}", c.html);
    assert_eq!(c.remote_images, 302);
}

const LATE_RULES: [&str; 18] = [
    "a:hover{background:url(https://l.example/h.png)}",
    "a:focus{background-image:url(https://l.example/f.png)}",
    "a:focus-within{background:url(https://l.example/w.png)}",
    "a:active{background:url(https://l.example/a.png)}",
    "p:target{background:url(https://l.example/t.png)}",
    "input:checked + b{background:url(https://l.example/c.png)}",
    "A:HOVER{background:url(https://l.example/u.png)}",
    r"a:ho\76 er{background:url(https://l.example/e.png)}",
    "a:not(:hover){background:url(https://l.example/n.png)}",
    "a:is(b, :active){background:url(https://l.example/i.png)}",
    "details[open] p{background:url(https://l.example/o.png)}",
    "details:open p{background:url(https://l.example/d.png)}",
    "@media not screen{p{background:url(https://l.example/m.png)}}",
    "@media (update:none){p{background:url(https://l.example/z.png)}}",
    "@media print{p{background:url(https://l.example/p.png)}}",
    "@media (min-width:700px) and (max-width:760px){p{background:url(https://l.example/w2.png)}}",
    "@media screen, print{p{background:url(https://l.example/s2.png)}}",
    "@media screen and (min-width:1px){@media print{p{background:url(https://l.example/q.png)}}}",
];

fn strict(html: &str, images: bool) -> Cleaned {
    clean_email(html, Arc::default(), images, true)
}

#[test]
fn images_in_hover_click_and_print_rules_stay_by_default() {
    for rule in LATE_RULES {
        let html = format!("<style>{rule}</style><p>x</p>");
        let c = allowed(&html);
        assert_eq!((c.remote_images, c.trackers), (1, 0), "{rule}: {}", c.html);
        assert!(c.html.contains("l.example"), "{rule}: {}", c.html);
        assert_eq!(c.image_addresses.len(), 1, "{rule}");
    }
}

#[test]
fn the_strict_option_drops_them_without_counting_trackers() {
    for rule in LATE_RULES {
        let html = format!("<style>{rule}</style><p>x</p>");
        for images in [false, true] {
            let c = strict(&html, images);
            assert_eq!((c.remote_images, c.trackers), (0, 0), "{rule}: {}", c.html);
            assert!(!c.html.contains("l.example"), "{rule}: {}", c.html);
            assert!(c.image_addresses.is_empty(), "{rule}");
        }
    }
}

#[test]
fn the_strict_option_leaves_other_rules_alone() {
    let html = "<style>a:hover{color:red; background:url(https://l.example/h.png)}\
                p{background:url(https://k.example/p.png)}\
                @media screen{b{background:url(https://k.example/s.png)}}\
                @media print{i{color:blue}}\
                a:visited{background:url(https://k.example/v.png)}</style>\
                <p style=\"background:url(https://k.example/s.png)\">x</p>";
    let c = strict(html, true);
    assert_eq!((c.remote_images, c.trackers), (4, 0), "{}", c.html);
    assert_eq!(
        c.image_addresses,
        [
            "https://k.example/p.png",
            "https://k.example/s.png",
            "https://k.example/v.png"
        ]
    );
    assert!(c.html.contains("a:hover{color:red}"), "{}", c.html);
    assert!(c.html.contains("@media print{i{color:blue}}"), "{}", c.html);
    // A rule that lost nothing and one with no image come out the same either way.
    assert_eq!(
        strict("<style>a:hover{color:red}</style>", true).html,
        allowed("<style>a:hover{color:red}</style>").html
    );
}

#[test]
fn the_strict_option_keeps_responsive_screen_rules() {
    for query in [
        "screen and (max-width:600px)",
        "only screen and (max-width:600px)",
        "all and (min-width:1px)",
        "screen",
    ] {
        let html = format!(
            "<style>@media {query}{{p{{background:url(https://k.example/r.png)}}}}</style><p>x</p>"
        );
        let c = strict(&html, true);
        assert_eq!(c.remote_images, 1, "{query}: {}", c.html);
        assert!(c.html.contains("k.example"), "{query}: {}", c.html);
    }
}

#[test]
fn the_strict_option_keeps_late_rules_from_revealing_images() {
    let body =
        "<a>x</a><div class=w><div style=\"background:url(https://t.example/hover)\">y</div></div>";
    let sheets = [
        ".w{display:none} a:hover~.w{display:block}",
        ".w{display:none} @media print{.w{display:block;visibility:visible}}",
        ".w{display:none} a:hover~.w{all:unset}",
        ".w{display:none} @media print{.w{all:unset}}",
        ".w{display:var(--d,none)} a:hover~.w{--d:block}",
        ".w{display:var(--d,none)} @media print{.w{--d:block}}",
        ".w{display:none} a:hover~.w{content-visibility:visible;position:static;width:auto}",
    ];
    for sheet in sheets {
        let c = strict(&format!("<style>{sheet}</style>{body}"), true);
        for bad in [
            "display:block",
            "visibility",
            "all:",
            "--d:",
            "position",
            "width:auto",
        ] {
            assert!(!c.html.contains(bad), "{sheet}: {}", c.html);
        }
        assert!(
            c.html.contains(".w{display:none}") || c.html.contains(".w{display:var(--d,none)}"),
            "{sheet}: {}",
            c.html
        );
    }
    // A screen rule cannot hide what paper would then show and load.
    for sheet in [
        "@media screen{.w{display:none}} .w{background:url(https://t.example/p)}",
        "@media only screen and (min-width:1px){.w{display:none}} .w{background:url(https://t.example/p)}",
        "@media screen{.w{--d:none}} .w{display:var(--d)}",
        "@media screen{.w{content-visibility:hidden;all:unset}} .w{background:url(https://t.example/p)}",
    ] {
        let c = strict(&format!("<style>{sheet}</style><div class=w>x</div>"), true);
        for bad in ["display:none", "--d:none", "content-visibility", "all:"] {
            assert!(!c.html.contains(bad), "{sheet}: {}", c.html);
        }
    }
    // Nor can it take the picture away on screen and leave it to load on paper.
    for sheet in [
        "@media screen{.w{background-image:none}} .w{background:url(https://t.example/p)}",
        "@media screen{.w{background:red}} .w{background:url(https://t.example/p)}",
        "@media screen{.w{list-style:none;border-image:none}} .w{list-style-image:url(https://t.example/p)}",
    ] {
        let c = strict(&format!("<style>{sheet}</style><div class=w>x</div>"), true);
        assert!(!c.html.contains("@media screen{.w{"), "{sheet}: {}", c.html);
    }
    let c = strict(
        "<style>@media screen{.w{background-image:none!important}}</style><div class=w style=\"background:url(https://t.example/p)\">x</div>",
        true,
    );
    assert!(!c.html.contains("background-image:none"), "{}", c.html);
    // What only recolours stays.
    let c = strict(
        "<style>a:hover{color:red;opacity:0.5;box-shadow:0 0 1px #000;font-weight:bold}</style>",
        true,
    );
    assert!(
        c.html
            .contains("a:hover{color:red;opacity:0.5;box-shadow:0 0 1px #000;font-weight:bold}"),
        "{}",
        c.html
    );
}

#[test]
fn the_strict_option_opens_details_so_nothing_loads_on_a_click() {
    let html = "<details><summary>View offer</summary>                <div style=\"background:url(https://t.example/clicked)\">z</div></details>";
    let c = strict(html, true);
    assert!(!c.html.contains("<details"), "{}", c.html);
    assert!(
        c.html.contains("View offer") && c.html.contains("clicked"),
        "{}",
        c.html
    );
    assert!(allowed(html).html.contains("<details"));
}
