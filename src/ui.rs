//! What every page shares: the menu, the style, and a little script. Pages work without the script,
//! apart from search and the list editors on the Settings page.

use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

/// Anyone running a changed version for others must point this at their own source.
const SOURCE: &str = "https://github.com/avsamano/channel-steer";

const STYLE: &str = include_str!("ui.css");
const SCRIPT: &str = include_str!("ui.js");

pub struct Part {
    pub name: &'static str,
    /// Addresses and names. The first is where the menu goes.
    pub pages: &'static [(&'static str, &'static str)],
}

/// Every page, in the order of the menu.
pub const PARTS: &[Part] = &[
    Part { name: "Home", pages: &[("/", "Home")] },
    Part {
        name: "Live",
        pages: &[
            ("/live", "On Now"),
            ("/live/events", "Live Events"),
            ("/live/rows", "Jellyfin's Rows"),
            ("/live/compare", "Compare"),
        ],
    },
    Part { name: "Channels", pages: &[("/channels", "All Channels"), ("/channels/copies", "Copies")] },
    Part {
        name: "Activity",
        pages: &[
            ("/activity", "Decisions"),
            ("/activity/streams", "Streams"),
            ("/activity/checks", "Checks"),
            ("/activity/problems", "Problems"),
        ],
    },
    Part {
        name: "Settings",
        pages: &[
            ("/settings", "Main"),
            ("/settings/connections", "Connections"),
            ("/settings/steering", "Steering"),
            ("/settings/events", "Guide and Events"),
            ("/settings/channels", "Channels"),
            ("/settings/checks", "Checks"),
            ("/settings/export", "Export"),
        ],
    },
];

/// Where pages used to be, so bookmarks still work.
pub const MOVED: &[(&str, &str)] = &[
    ("/on-now", "/live"),
    ("/events", "/live/events"),
    ("/why", "/live/compare"),
    ("/guide", "/live/rows"),
    ("/settings/guide", "/live/rows"),
    ("/streams", "/activity/streams"),
    ("/checks", "/activity/checks"),
    ("/copies", "/channels/copies"),
    ("/problems", "/activity/problems"),
    ("/export", "/settings/export"),
    ("/export/download", "/settings/export/download"),
];

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A colored label. `kind` is good, warn, bad, or blank.
pub fn pill(kind: &str, text: &str) -> String {
    format!("<span class=\"pill {kind}\">{}</span>", escape(text))
}

/// A box at the top of a page that says something important.
pub fn note(kind: &str, html: &str) -> String {
    format!("<p class=\"note {kind}\">{html}</p>")
}

pub fn time(at: &str) -> String {
    format!("<time datetime=\"{at}\">{at}</time>")
}

/// A search box for the tables inside `within`, with choices for rows marked with `data-f`.
pub fn search(within: &str, what: &str, choices: &[(&str, &str)]) -> String {
    let pick = if choices.is_empty() {
        String::new()
    } else {
        let options: String =
            choices.iter().map(|(value, name)| format!("<option value=\"{value}\">{name}</option>")).collect();
        format!("<select aria-label=\"Show\"><option value=\"\">Show everything</option>{options}</select>")
    };
    format!(
        "<div class=find data-in=\"{within}\"><input type=search placeholder=\"Search {what}\" aria-label=\"Search {what}\">{pick}<small></small></div>"
    )
}

pub fn page(path: &str, title: &str, body: &str) -> String {
    let section = if path.starts_with("/channel/") { "/channels" } else { path };
    let here = PARTS.iter().find(|p| p.pages.iter().any(|(to, _)| *to == section));
    let link = |to: &str, name: &str, on: bool| {
        let mark = if on { " aria-current=page" } else { "" };
        format!("<a href=\"{to}\"{mark}>{name}</a>")
    };
    let menu: String =
        PARTS.iter().map(|p| link(p.pages[0].0, p.name, here.is_some_and(|h| h.name == p.name))).collect();
    let tabs = here.filter(|p| p.pages.len() > 1).map_or(String::new(), |p| {
        let tabs: String = p.pages.iter().map(|(to, name)| link(to, name, *to == path)).collect();
        format!("<nav class=tabs aria-label=\"{}\">{tabs}</nav>", p.name)
    });
    // Some pages read the whole guide first, so say that the click worked.
    format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <title>{title} - channel-steer</title><style>{STYLE}</style></head><body>\
         <header id=top><nav aria-label=Main>{menu}</nav><span id=wait hidden>Loading...</span></header>{tabs}\
         <main><h1>{title}</h1>{body}</main>\
         <footer><a href=\"#top\">Back to top</a><br>channel-steer {} is free software under the GNU AGPL v3. \
         <a href=\"{SOURCE}\">Source code</a></footer><script>{SCRIPT}</script></body></html>",
        env!("CARGO_PKG_VERSION")
    )
}

pub fn ok(path: &str, title: &str, body: &str) -> Response {
    Html(page(path, title, body)).into_response()
}

/// An error that still has the menu, so there's a way back.
pub fn problem(path: &str, title: &str, status: StatusCode, what: &str) -> Response {
    let again = if path.is_empty() { String::new() } else { format!(" <a href=\"{path}\">Try again</a>") };
    (status, Html(page(path, title, &note("bad", &format!("{}.{again}", escape(what)))))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_addresses_go_to_real_pages() {
        let real = |to: &str| PARTS.iter().flat_map(|p| p.pages).any(|(at, _)| *at == to);
        for (from, to) in MOVED {
            assert!(real(to) || *to == "/settings/export/download", "{from} goes to {to}");
            assert!(!real(from), "{from} is still a page");
        }
    }
}
