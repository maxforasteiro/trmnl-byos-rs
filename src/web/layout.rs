//! Page layouts (docs/spec/web.md §2.6, §3.1, §3.3).

use super::{
    ctx::{Ctx, Flash},
    html::{asset, esc, tooltip_id},
};

pub fn flash_html(f: &Flash) -> String {
    let mut o = String::new();
    if let Some(a) = &f.alert {
        o.push_str(&format!(r#"<div class="site-alert"><p>{}</p></div>"#, esc(a)));
    }
    if let Some(n) = &f.notice {
        // Gallery import notices carry a link and are trusted markup produced by this app.
        let text = if n.starts_with("<a href=\"/") { n.clone() } else { esc(n) };
        o.push_str(&format!(r#"<div class="site-notice"><p>{text}</p></div>"#));
    }
    o
}

const MENU: &[(&str, &str)] = &[
    ("Dashboard", "/"),
    ("Designs", "/designs"),
    ("Screens", "/screens"),
    ("Playlists", "/playlists"),
    ("Devices", "/devices"),
    ("Models", "/models"),
    ("Extensions", "/extensions"),
    ("Firmware", "/firmware"),
    ("Users", "/users"),
    ("Logout", "/logout"),
];

fn header(ctx: &Ctx) -> String {
    let mut items = String::new();
    for (label, path) in MENU {
        let active = (*path == "/" && ctx.path == "/") || (*path != "/" && ctx.path.starts_with(path));
        let state = if active { r#" data-state="active""# } else { "" };
        items.push_str(&format!(r#"<li class="item"><a href="{path}" class="link"{state}>{label}</a></li>"#));
    }
    format!(
        r#"<a href="/" class="site-label"><img src="{}" alt="Logo" width="30" height="30"><h1 class="label">Terminus</h1></a><nav class="site-navigation"><input type="checkbox" id="navigation-toggle" class="checkbox"><label for="navigation-toggle" class="label"><span class="toggle"></span></label><ul class="site-menu">{items}</ul></nav>"#,
        asset("logos/salmon.svg")
    )
}

fn git_link(ctx: &Ctx) -> String {
    let c = &ctx.state.config;
    match (&c.git_tag, &c.git_latest_sha) {
        (Some(tag), sha) if sha.is_none() || sha.as_deref() == Some(tag.as_str()) => {
            format!(r#"<a class="link" href="https://alchemists.io/projects/terminus/versions/{0}/">Version {0}</a>"#, esc(tag))
        }
        (Some(tag), Some(sha)) => {
            format!(r#"<a class="link" href="https://github.com/usetrmnl/terminus/commit/{}">Latest (ahead of {})</a>"#, esc(sha), esc(tag))
        }
        (None, Some(sha)) => format!(r#"<a class="link" href="https://github.com/usetrmnl/terminus/commit/{0}">Latest ({0})</a>"#, esc(sha)),
        _ => String::new(),
    }
}

fn footer(ctx: &Ctx) -> String {
    let links: [(&str, &str, &str, &str); 6] = [
        ("https://trmnl.com", "logos/black.svg", "trmnl", "TRMNL"),
        ("https://help.usetrmnl.com", "icons/help.svg", "help", "Help"),
        ("/problem_details", "icons/problem_details.svg", "problem_details", "Problem Details"),
        ("https://alchemists.io/feeds/projects/terminus.xml", "icons/syndication.svg", "syndication", "Syndication"),
        ("https://www.youtube.com/playlist?list=PLrBM92erso_AFRIDfFGRMEJnEc3lki9Qb", "icons/youtube.svg", "you_tube", "YouTube"),
        ("https://github.com/usetrmnl/terminus", "icons/git.svg", "source", "Source"),
    ];
    let mut icons = String::new();
    let mut tips = String::new();
    for (href, img, id, label) in links {
        icons.push_str(&format!(
            r#"<li class="item"><a href="{href}" class="link" interestfor="tooltip-action-{id}"><img class="icon" src="{}" alt="{label}" width="30" height="30" loading="lazy"></a></li>"#,
            asset(img)
        ));
        tips.push_str(&tooltip_id(label, id));
    }
    format!(r#"<ul class="links"><li class="item">{}</li></ul><ul class="links">{icons}</ul>{tips}"#, git_link(ctx))
}

/// The admin layout.
pub fn app(ctx: &Ctx, title: &str, body: &str) -> String {
    format!(
        r##"<!DOCTYPE html><html lang="en"><head><meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no"><title>{title} | Terminus</title><meta charset="utf-8"><meta name="description" content="A TRMNL server."><meta name="author" content="TRMNL"><meta name="mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-status-bar-style" content="black"><meta name="view-transition" content="same-origin"><meta name="htmx-config" content='{{"defaultSwap":"outerHTML"}}'><link title="Terminus: Icon" rel="icon" href="{icon}" type="image/svg+xml"><link title="Terminus: Apple Icon" rel="apple-touch-icon" href="{apple}"><link title="Terminus: Manifest" rel="manifest" href="{manifest}"><link title="Terminus: Versions" rel="alternate" href="https://alchemists.io/feeds/projects/terminus.xml" type="application/atom+xml"><link title="Terminus: Stylesheet" rel="stylesheet" href="{css}"><script src="{js}" defer></script></head><body class="site-page"><header class="site-header">{header}</header><main class="site-body">{flash}{body}</main><footer class="site-footer">{footer}</footer></body></html>"##,
        title = esc(title),
        icon = asset("logos/salmon.svg"),
        apple = asset("logos/apple.png"),
        manifest = asset("manifest.webmanifest"),
        css = asset("app.css"),
        js = asset("app.js"),
        header = header(ctx),
        flash = flash_html(&ctx.flash),
        footer = footer(ctx),
    )
}

/// Layout of the login/register pages (no menu, no footer, no htmx).
pub fn auth(ctx: &Ctx, title: &str, body: &str) -> String {
    format!(
        r##"<!DOCTYPE html><html lang="en"><head><meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no"><title>{title} | Terminus</title><meta charset="utf-8"><meta name="description" content="A TRMNL server."><meta name="author" content="TRMNL"><meta name="mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-status-bar-style" content="black"><meta name="view-transition" content="same-origin"><meta name="htmx-config" content='{{"selfRequestsOnly":true}}'><link title="Terminus: Icon" rel="icon" href="{icon}" type="image/svg+xml"><link title="Terminus: Apple Icon" rel="apple-touch-icon" href="{apple}"><link title="Terminus: Manifest" rel="manifest" href="{manifest}"><link title="Terminus: Stylesheet" rel="stylesheet" href="{css}"><script src="{js}" defer></script></head><body class="site-page site-authentication"><header><a href="/" class="site-label"><img src="{icon}" alt="Logo" width="30" height="30"><h1 class="label">Terminus</h1></a></header><main class="site-body">{flash}<div class="content"><section class="panel">{body}</section></div></main></body></html>"##,
        title = esc(title),
        icon = asset("logos/salmon.svg"),
        apple = asset("logos/apple.png"),
        manifest = asset("manifest.webmanifest"),
        css = asset("auth.css"),
        js = asset("auth.js"),
        flash = flash_html(&ctx.flash),
    )
}
