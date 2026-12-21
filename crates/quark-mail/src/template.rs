//! HTML email bodies in Quark's style: the header render, a paper pane with the message, and the
//! lockup with one line under it. Tables and inline styles only, so Gmail, Outlook and Apple Mail
//! agree; a `<style>` block adds dark mode and the phone layout where the client supports it.
//!
//! Colours are the dashboard's tokens (`web/src/ui/tokens.css`): white ground, the `#f2f2f1`
//! pane, green-black ink in three levels, the ink pill for the one action; in dark, the night
//! ground and the light pill. The images are inline (CID) parts, so nothing loads from the web.
//!
//! Nothing here names a host: the footer's link is the address the caller passes in.

/// The header render, attached inline as `cid:header-light` and `cid:header-dark`. 1120 × 288,
/// shown at 560 × 144.
pub const HEADER_LIGHT: &[u8] = include_bytes!("../assets/header-light.jpg");
pub const HEADER_DARK: &[u8] = include_bytes!("../assets/header-dark.jpg");
/// The lockup for the footer, in ink and in white (`cid:lockup-ink`, `cid:lockup-white`).
/// 176 × 52, shown at 88 × 26. Email clients do not draw SVG, so these are PNGs.
pub const LOCKUP_INK: &[u8] = include_bytes!("../assets/lockup-ink.png");
pub const LOCKUP_WHITE: &[u8] = include_bytes!("../assets/lockup-white.png");

/// Every inline image: its content id, its type and its bytes.
pub const IMAGES: [(&str, &str, &[u8]); 4] = [
    ("header-light", "image/jpeg", HEADER_LIGHT),
    ("header-dark", "image/jpeg", HEADER_DARK),
    ("lockup-ink", "image/png", LOCKUP_INK),
    ("lockup-white", "image/png", LOCKUP_WHITE),
];

const FONT: &str = "-apple-system,BlinkMacSystemFont,'Geist','Segoe UI','Helvetica Neue',Helvetica,Arial,sans-serif";
const MONO: &str =
    "'JetBrains Mono',ui-monospace,'SF Mono',SFMono-Regular,Menlo,Consolas,monospace";

// The light tokens. Dark ones are in `STYLE`.
const GROUND: &str = "#ffffff";
const PANE: &str = "#f2f2f1";
const CARD: &str = "#ffffff";
const INK: &str = "#181d16";
const SOFT: &str = "#6b6f6a";
const FAINT: &str = "#888b87";
const LINE: &str = "rgba(24,29,22,0.1)";
const ON_INK: &str = "#f5f5f4";
const OK: &str = "#4f9e2c";
const OK_DOT: &str = "#7fce4a";

/// One piece of an email body, in order.
#[derive(Clone, Debug)]
pub enum Block<'a> {
    /// The lede: a lead sentence in ink, then the rest in the soft ink, as one paragraph. With
    /// `avatar`, that name's initials come first, as the dashboard draws them.
    Lede {
        avatar: Option<&'a str>,
        lead: &'a str,
        rest: &'a str,
    },
    /// The ink pill, then the link written out for clients that drop buttons.
    Button { label: &'a str, url: &'a str },
    /// A caption, then one value to copy in monospace on a card.
    Code { caption: &'a str, value: &'a str },
    /// Label and value rows on a card, under a green status line.
    Status {
        ok: &'a str,
        rows: &'a [(&'a str, &'a str)],
    },
    /// Small faint print.
    Note(&'a str),
}

/// A whole message.
#[derive(Clone, Debug)]
pub struct Email<'a> {
    /// Shown by inboxes after the subject; hidden in the message.
    pub preheader: &'a str,
    /// The heading, and the document's `<title>`.
    pub title: &'a str,
    pub blocks: &'a [Block<'a>],
    /// The server's address, like `https://quark.example.com`. The footer links to it.
    pub site: &'a str,
}

/// The dashboard's avatar colours and pick (`web/src/ui/controls.tsx`, `avatarColor`): a wrapping
/// 31× hash of the name's bytes.
const AVATAR_COLORS: [&str; 7] = [
    "#146ddd", "#2f8f3a", "#1593c9", "#c56a1c", "#7c5cd6", "#0e8f9b", "#b34d6b",
];

pub(crate) fn avatar_color(name: &str) -> &'static str {
    let h = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    AVATAR_COLORS[h as usize % AVATAR_COLORS.len()]
}

/// Up to two initials, as the dashboard draws them: the first letter of each word, splitting on
/// spaces, `@`, dots, underscores and hyphens.
pub(crate) fn initials(name: &str) -> String {
    let s: String = name
        .split(|c: char| c.is_whitespace() || matches!(c, '@' | '.' | '_' | '-'))
        .filter(|w| !w.is_empty())
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    if s.is_empty() { "?".into() } else { s }
}

fn avatar(name: &str, size: u32) -> String {
    format!(
        r##"<div style="width:{size}px;height:{size}px;line-height:{size}px;border-radius:999px;background:{bg};color:#ffffff;font-size:{fs}px;font-weight:600;text-align:center;font-family:{FONT};mso-line-height-rule:exactly">{ini}</div>"##,
        bg = avatar_color(name),
        fs = size * 2 / 5,
        ini = esc(&initials(name)),
    )
}

/// Escapes text for HTML, in content and in attribute values.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// The host of `site`, for showing: no scheme, no path, no trailing slash.
pub fn host_of(site: &str) -> &str {
    let rest = site.split_once("://").map_or(site, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

fn block(b: &Block) -> String {
    match b {
        Block::Lede {
            avatar: who,
            lead,
            rest,
        } => {
            let text = format!(
                r##"<p class="soft" style="margin:0;font-size:16px;line-height:24px;color:{SOFT};mso-line-height-rule:exactly"><span class="ink" style="color:{INK};font-weight:500">{}</span> {}</p>"##,
                esc(lead),
                esc(rest)
            );
            match who {
                None => format!(r##"<div style="margin-top:12px">{text}</div>"##),
                // A 24px cell beside the text: the avatar sits on the first line, and wrapped
                // lines hang under the text.
                Some(n) => format!(
                    r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin-top:12px"><tr><td valign="top" width="24" style="width:24px;padding:0 10px 0 0">{}</td><td valign="top">{text}</td></tr></table>"##,
                    avatar(n, 24)
                ),
            }
        }
        Block::Button { label, url } => {
            let (label, url) = (esc(label), esc(url));
            format!(
                r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin-top:26px"><tr><td class="btn" bgcolor="{INK}" style="background:{INK};border-radius:999px"><a class="btn-ink" href="{url}" target="_blank" style="display:inline-block;padding:11px 22px;font-family:{FONT};font-size:15px;line-height:18px;font-weight:500;letter-spacing:-0.01em;color:{ON_INK};text-decoration:none;border-radius:999px">{label}</a></td></tr></table><p class="faint" style="margin:18px 0 0;font-size:12.5px;line-height:18px;color:{FAINT}">Or paste this link into your browser:<br><a class="soft" href="{url}" target="_blank" style="color:{SOFT};text-decoration:underline;word-break:break-all;font-family:{MONO};font-size:12px">{url}</a></p>"##
            )
        }
        Block::Status { ok, rows } => {
            let mut trs = String::new();
            for (k, v) in rows.iter() {
                trs.push_str(&format!(
                    r##"<tr><td class="faint rule" width="96" style="padding:10px 12px 10px 0;border-top:1px solid {LINE};font-size:13px;line-height:18px;color:{FAINT};white-space:nowrap;vertical-align:top">{}</td><td class="ink rule" style="padding:10px 0;border-top:1px solid {LINE};font-family:{MONO};font-size:12.5px;line-height:18px;color:{INK};word-break:break-all">{}</td></tr>"##,
                    esc(k),
                    esc(v)
                ));
            }
            format!(
                r##"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin-top:26px"><tr><td class="card" bgcolor="{CARD}" style="background:{CARD};border-radius:11px;padding:14px 18px 4px"><p class="ok" style="margin:0 0 10px;font-size:13px;line-height:18px;font-weight:500;color:{OK}"><span style="display:inline-block;width:7px;height:7px;border-radius:999px;background:{OK_DOT};margin-right:8px;vertical-align:1px"></span>{}</p><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0">{trs}</table></td></tr></table>"##,
                esc(ok)
            )
        }
        Block::Note(t) => format!(
            r##"<p class="faint" style="margin:26px 0 0;font-size:12.5px;line-height:18px;color:{FAINT}">{}</p>"##,
            esc(t)
        ),
        Block::Code { caption, value } => format!(
            r##"<p class="soft" style="margin:26px 0 0;font-size:13px;line-height:19px;color:{SOFT}">{}</p><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin-top:10px"><tr><td class="card ink" bgcolor="{CARD}" style="background:{CARD};border-radius:11px;padding:14px 18px;font-family:{MONO};font-size:15px;line-height:22px;letter-spacing:0.02em;color:{INK};word-break:break-all">{}</td></tr></table>"##,
            esc(caption),
            esc(value)
        ),
    }
}

const STYLE: &str = r##"
:root { color-scheme: light dark; supported-color-schemes: light dark; }
body { margin: 0; padding: 0; -webkit-text-size-adjust: 100%; }
a { color: inherit; }
@media (max-width: 600px) {
  .pad { padding: 12px 8px 24px !important; }
  .pane { padding: 28px 22px 30px !important; }
  .h1 { font-size: 22px !important; line-height: 28px !important; }
}
@media (prefers-color-scheme: dark) {
  .page { background: #10120f !important; }
  .pane { background: #191b18 !important; }
  .card { background: #20231f !important; }
  .rule { border-color: rgba(236,236,234,0.1) !important; }
  .ink { color: #ececea !important; }
  .soft { color: #989997 !important; }
  .faint { color: #757873 !important; }
  .ok { color: #7fce4a !important; }
  .btn { background: #ececea !important; }
  .btn-ink { color: #10120f !important; }
  .light-only { display: none !important; }
  .dark-only { display: block !important; max-height: none !important; overflow: visible !important; }
}
"##;

/// The whole HTML document.
pub fn render(e: &Email) -> String {
    let mut pane = format!(
        r##"<h1 class="ink h1" style="margin:0;font-size:24px;line-height:30px;font-weight:500;letter-spacing:-0.02em;color:{INK};mso-line-height-rule:exactly">{}</h1>"##,
        esc(e.title)
    );
    for b in e.blocks {
        pane.push_str(&block(b));
    }

    // Each image in light and in dark. The dark one is hidden until the dark style shows it, so
    // clients without dark mode (and Outlook, which ignores `display:none` on images in tables)
    // keep the light one alone.
    let header = format!(
        r##"<tr><td><img class="light-only" src="cid:header-light" width="560" alt="Quark" style="display:block;width:100%;max-width:560px;height:auto;border:0;border-radius:14px;background:{PANE}"><div class="dark-only" style="display:none;max-height:0;overflow:hidden;mso-hide:all"><img src="cid:header-dark" width="560" alt="Quark" style="display:block;width:100%;max-width:560px;height:auto;border:0;border-radius:14px;background:#10120f"></div></td></tr>"##
    );
    let host = esc(host_of(e.site));
    let site = esc(e.site);
    let footer = format!(
        r##"<tr><td style="padding:26px 4px 0"><img class="light-only" src="cid:lockup-ink" width="88" height="26" alt="Quark" style="display:block;width:88px;height:26px;border:0"><div class="dark-only" style="display:none;max-height:0;overflow:hidden;mso-hide:all"><img src="cid:lockup-white" width="88" height="26" alt="Quark" style="display:block;width:88px;height:26px;border:0"></div><p class="faint" style="margin:12px 0 0;font-size:12.5px;line-height:18px;color:{FAINT}">Sent by Quark at <a class="soft" href="{site}" target="_blank" style="color:{SOFT};text-decoration:none">{host}</a></p></td></tr>"##
    );

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="supported-color-schemes" content="light dark">
<title>{title}</title>
<style>{STYLE}</style>
</head>
<body class="page" style="margin:0;padding:0;background:{GROUND}">
<div style="display:none;max-height:0;overflow:hidden;mso-hide:all;font-size:1px;line-height:1px;color:transparent">{preheader}&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;</div>
<table role="presentation" class="page" width="100%" cellpadding="0" cellspacing="0" border="0" bgcolor="{GROUND}" style="background:{GROUND}">
<tr><td align="center" class="pad" style="padding:24px 12px 36px">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="max-width:560px;font-family:{FONT};-webkit-font-smoothing:antialiased">
{header}
<tr><td style="padding-top:6px"><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0"><tr><td class="pane" bgcolor="{PANE}" style="background:{PANE};border-radius:14px;padding:36px 34px 34px">{pane}</td></tr></table></td></tr>
{footer}
</table>
</td></tr>
</table>
</body>
</html>
"##,
        title = esc(e.title),
        preheader = esc(e.preheader),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_block() -> Email<'static> {
        Email {
            preheader: "pre <x>",
            title: "Join \"A&B\"",
            blocks: &[
                Block::Lede {
                    avatar: Some("Grace <Hopper>"),
                    lead: "Lead.",
                    rest: "Rest <b>.",
                },
                Block::Button {
                    label: "Go <now>",
                    url: "https://q.example.com/?a=1&b=\"2\"",
                },
                Block::Status {
                    ok: "Works & sends",
                    rows: &[("Server", "https://q.example.com"), ("To <you>", "a@b")],
                },
                Block::Note("note <i>"),
                Block::Code {
                    caption: "c",
                    value: "tok<en>",
                },
            ],
            site: "https://q.example.com/path?x=<y>",
        }
    }

    #[test]
    fn escapes_and_renders_every_block() {
        let html = render(&every_block());
        assert!(html.contains("<title>Join &quot;A&amp;B&quot;</title>"));
        assert!(html.contains("pre &lt;x&gt;"));
        assert!(html.contains("Rest &lt;b&gt;."));
        assert!(html.contains("Go &lt;now&gt;"));
        assert!(html.contains("href=\"https://q.example.com/?a=1&amp;b=&quot;2&quot;\""));
        assert!(html.contains("Works &amp; sends"));
        assert!(html.contains("To &lt;you&gt;"));
        assert!(html.contains("note &lt;i&gt;"));
        assert!(html.contains("tok&lt;en&gt;"));
        assert!(
            html.contains(">G&lt;</div>"),
            "the avatar's initials, escaped"
        );
        assert!(html.contains("x=&lt;y&gt;"), "the site is escaped too");
        for bad in ["<x>", "<b>.", "<now>", "<i>", "<en>", "<you>", "<Hopper>"] {
            assert!(!html.contains(bad), "{bad} left unescaped");
        }
        // The link a button stands for is written out too, for clients that drop buttons.
        // The button, and the written-out link's href and text.
        assert_eq!(html.matches("https://q.example.com/?a=1").count(), 3);
    }

    #[test]
    fn every_inline_image_is_referenced() {
        let html = render(&every_block());
        for (cid, _, bytes) in IMAGES {
            assert!(html.contains(&format!("cid:{cid}")), "{cid}");
            assert!(!bytes.is_empty());
        }
    }

    #[test]
    fn the_footer_names_the_host_it_was_given_and_no_other() {
        let e = Email {
            preheader: "p",
            title: "t",
            blocks: &[Block::Note("n")],
            site: "https://quark.example.org",
        };
        let html = render(&e);
        assert!(html.contains(">quark.example.org</a>"));
        assert!(
            !html.contains("example.com"),
            "the template names no host of its own"
        );
        assert_eq!(host_of("http://localhost:18200/"), "localhost:18200");
        assert_eq!(host_of("quark.example.org"), "quark.example.org");
    }

    #[test]
    fn avatars_match_the_dashboard() {
        assert_eq!(initials("grace@example.com"), "GE");
        assert_eq!(initials("Grace Hopper"), "GH");
        assert_eq!(initials("ada-l"), "AL");
        assert_eq!(initials("  ada  "), "A");
        assert_eq!(initials(""), "?");
        // The colours web/src/ui/controls.tsx avatarColor picks for these names.
        assert_eq!(avatar_color("ada"), "#c56a1c");
        assert_eq!(avatar_color("grace"), "#2f8f3a");
        assert!(avatar("<b>", 24).contains(">&lt;</div>"));
    }
}
