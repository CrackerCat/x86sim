//! The Apple Account, one sign-in wherever the hub needs it: Settings › Apple Account (the account, what it can do,
//! signing in and out) and Develop's Download Xcode (a dialog that signs in first when the download needs it). The
//! steps, in order: Apple's SDK terms (I agree, once), the Apple ID and password, the two-factor code or a choice,
//! done. The Apple ID and password go to this machine's own server only (core share/hub/account.rs), which turns the
//! password into Apple's SRP proof and never keeps it.
use crate::api;
use crate::poll::{use_poll, Poll};
use crate::ui::*;
use dioxus::prelude::*;
use serde_json::{json, Value};

/// The account's view (polled) and its requests (`post("login", body)` …; the answer is the new view)
pub fn use_account() -> (Poll<Value>, impl FnMut(&'static str, Value) + Copy) {
    let data = use_poll::<Value>(|| Some("/api/hub/account".into()), 1500);
    let post = move |what: &'static str, body: Value| {
        spawn(async move {
            match api::post(&format!("/api/hub/account/{what}"), body).await {
                Ok(v) => data.set(v),
                Err(e) => toast_err(e),
            }
        });
    };
    (data, post)
}

/// What the view says, read once per render
#[derive(Clone, PartialEq, Default)]
pub struct Acct {
    pub terms_ok: bool,
    pub terms_on: String,
    pub terms_text: String,
    pub terms_url: String,
    pub signed_in: bool,
    pub expired: bool,
    pub downloads_ok: bool,
    pub downloads: String,
    pub signing_ok: bool,
    pub signing_line: String,
    /// why the last sign-in's xtool part didn't work
    pub signing_error: Option<String>,
    pub apple_id: String,
    pub signed_in_on: String,
    pub trusted_until: String,
    pub store: String,
    pub error: Option<String>,
    pub checking: bool,
    /// a sign-in is running (not finished)
    pub running: bool,
    /// any sign-in, running or finished with an error
    pub run: Value,
    pub known: bool,
}

pub fn acct(v: &Value) -> Acct {
    let st = &v["status"];
    let s = st.is_object() && st["error"].is_null();
    let g = |k: &str| if s { st[k].as_str().unwrap_or("").to_string() } else { String::new() };
    let t = &v["terms"];
    Acct {
        terms_ok: t["accepted"].as_str().is_some_and(|a| !a.is_empty()),
        terms_on: t["accepted"].as_str().unwrap_or("").to_string(),
        terms_text: t["text"].as_str().unwrap_or("").to_string(),
        terms_url: t["url"].as_str().unwrap_or("").to_string(),
        signed_in: s && st["signed_in"] == true,
        expired: s && (st["session_ok"] == false || st["expired"] == true),
        downloads_ok: s && st["downloads"] == "ok",
        downloads: g("downloads"),
        signing_ok: s && st["signing_ok"] == true,
        signing_line: g("signing_line"),
        signing_error: v["signing_error"].as_str().filter(|e| !e.is_empty()).map(String::from),
        apple_id: if s && st["signed_in"] == true { g("apple_id") } else { v["apple_id"].as_str().unwrap_or("").to_string() },
        signed_in_on: g("signed_in_on"),
        trusted_until: g("trusted_until"),
        store: g("store"),
        error: st["error"].as_str().map(String::from),
        checking: v["checking"] == true,
        running: v["run"].is_object() && v["run"]["done"].is_null(),
        run: v["run"].clone(),
        known: !st.is_null(),
    }
}

/// Apple's SDK terms: what they say (a short fact on screen, the whole text in the tip and the button's description),
/// Apple's agreement, and I agree
#[component]
fn Terms(a: Acct, post: EventHandler<(&'static str, Value)>) -> Element {
    let did = use_id("terms");
    rsx! {
        Row { icon: "shield-check", title: "Apple's SDK terms", detail: "Apple-branded computers only", tip: a.terms_text.clone(),
            trailing: rsx! {
                a { class: "btn outline sm", href: "{a.terms_url}", target: "_blank", rel: "noopener noreferrer", "aria-label": "Read Apple's Xcode and Apple SDKs Agreement", Icon { name: "book-open" } "Read" }
                button { class: "btn sm", r#type: "button", "aria-describedby": "{did}", onclick: move |_| post.call(("agree", json!({}))), "I agree" }
            },
            below: rsx! { span { id: "{did}", class: "sr-only", "{a.terms_text}" } }
        }
    }
}

/// The sign-in's steps after the terms: a running sign-in (its line, the code, a choice), its error, or the form.
/// `form`: show the form (otherwise only a running sign-in shows). `xtool_only`: offer xtool's sign-in alone.
#[component]
pub fn SignIn(a: Acct, post: EventHandler<(&'static str, Value)>, #[props(default)] form: bool, #[props(default)] xtool_only: bool, #[props(default)] xtool: bool) -> Element {
    let mut id = use_signal(|| None::<String>);
    let mut pw = use_signal(String::new);
    let mut code = use_signal(String::new);
    let apple_id = id().unwrap_or_else(|| a.apple_id.clone());
    let run = a.run.clone();
    let prompt = run["waiting"]["code"].clone();
    let choice = run["waiting"]["choice"].clone();
    let len = prompt["length"].as_u64().filter(|n| *n > 0).unwrap_or(6);
    let sent = prompt["sent"].as_str().unwrap_or("").to_string();
    let what = match sent.as_str() { "sms" => format!("Code texted to {}", prompt["sms_to"].as_str().unwrap_or("")), "xtool" => "Code for xtool's sign-in".into(), _ => "Code from your Apple devices".into() };
    let phones = prompt["phones"].as_array().cloned().unwrap_or_default();
    let retry = prompt["retry"] == true;
    let a2 = apple_id.clone();
    let mut login = move |only: bool| {
        let a = a2.trim().to_string();
        if a.is_empty() || pw().is_empty() { return; }
        let p = pw();
        pw.set(String::new());
        post.call(("login", json!({"apple_id": a, "password": p, "signing": true, "signing_only": only})));
    };
    let mut l2 = login.clone();
    let mut verify = move || {
        let c = code().trim().to_string();
        if !c.is_empty() {
            code.set(String::new());
            post.call(("code", json!({"code": c})));
        }
    };
    let mut v2 = verify;
    let ready = !pw().is_empty() && !apple_id.trim().is_empty();
    if !a.terms_ok {
        return rsx! { Terms { a: a.clone(), post } };
    }
    rsx! {
        if run.is_object() {
            Row { icon: "log-in", title: "Signing in", detail: run["last"].as_str().unwrap_or("Contacting Apple…").to_string(),
                trailing: (if !run["done"].is_null() { rsx! { button { class: "btn outline xs", r#type: "button", "aria-label": "Close the sign-in", onclick: move |_| post.call(("dismiss", json!({}))), "Close" } } } else { rsx! {} }),
                below: (if prompt.is_object() {
                    rsx! {
                        div { class: "flex flex-col gap-2.5 rounded-lg border bg-zinc-50/80 p-3 dark:bg-zinc-950/50",
                            if retry { span { id: "acct-code-err", class: "text-xs font-medium text-red-700 dark:text-red-400", "Wrong code" } }
                            label { r#for: "acct-code", class: "text-xs font-medium text-zinc-700 dark:text-zinc-300", "{what}" }
                            div { class: "flex flex-wrap items-center gap-2",
                                input { id: "acct-code", class: "input w-44 text-center font-mono text-base tracking-[0.4em]", inputmode: "numeric", autocomplete: "one-time-code", maxlength: "{len}", placeholder: "{\"0\".repeat(len as usize)}", autofocus: true,
                                    "aria-invalid": "{retry}", "aria-describedby": if retry { Some("acct-code-err") } else { None },
                                    value: "{code}",
                                    oninput: move |e| { let c: String = e.value().chars().filter(|c| c.is_ascii_digit()).collect(); let full = c.len() as u64 == len; code.set(c); if full { v2() } },
                                    onkeydown: move |e| if e.key() == Key::Enter { verify() } }
                                button { class: "btn sm", r#type: "button", disabled: code().trim().is_empty(), onclick: move |_| { let c = code().trim().to_string(); code.set(String::new()); post.call(("code", json!({"code": c}))); }, "Verify" }
                            }
                            if sent != "xtool" && !phones.is_empty() {
                                div { class: "flex flex-wrap items-center gap-2 text-xs text-zinc-600 dark:text-zinc-400", role: "group", "aria-label": "Text the code to", "Text it to"
                                    for ph in phones { { let pid = ph["id"].as_u64().unwrap_or(0); let num = ph["number"].as_str().unwrap_or("").to_string(); rsx! { button { key: "{pid}", class: "btn outline xs", r#type: "button", "aria-label": "Text the code to {num}", onclick: move |_| post.call(("code", json!({"sms": pid}))), "{num}" } } } }
                                }
                            }
                        }
                    }
                } else if choice.is_object() {
                    rsx! {
                        div { class: "flex flex-col gap-2 rounded-lg border bg-zinc-50/80 p-3 dark:bg-zinc-950/50",
                            span { class: "text-xs font-medium text-zinc-700 dark:text-zinc-300", "{choice[\"title\"].as_str().unwrap_or(\"\")}" }
                            div { class: "flex flex-wrap gap-2", role: "group", "aria-label": "{choice[\"title\"].as_str().unwrap_or(\"\")}",
                                for (i, o) in choice["options"].as_array().cloned().unwrap_or_default().into_iter().enumerate() { button { key: "{i}", class: "btn outline sm", r#type: "button", onclick: move |_| post.call(("choice", json!({"i": i}))), "{o.as_str().unwrap_or(\"\")}" } }
                            }
                        }
                    }
                } else if run["done"].is_null() { rsx! { Bar { value: None, label: "Signing in" } } }
                else if let Some(e) = run["error"].as_str() { rsx! { ErrorLine { text: e.to_string() } } }
                else { rsx! {} })
            }
        } else if form {
            // one sign-in for both: the developer downloads, and xtool's (signing) with the same password entry
            form { "aria-label": if xtool { "xtool sign-in" } else { "Apple Account sign-in" }, class: "divide-y", autocomplete: "on", onsubmit: move |e| { e.prevent_default(); login(xtool) },
                div { class: "grid grid-cols-1 gap-4 p-4 sm:grid-cols-2",
                    FormField { label: "Apple ID", tip: "Any free Apple ID", for_id: "acct-id",
                        input { id: "acct-id", class: "input", r#type: "email", name: "username", spellcheck: "false", required: true, autocomplete: "username", placeholder: "you@example.com", value: "{apple_id}", oninput: move |e| id.set(Some(e.value())) }
                    }
                    FormField { label: "Password", tip: "Sent only to this machine's x86Sim, which turns it into Apple's SRP proof; never stored or logged", for_id: "acct-pw",
                        input { id: "acct-pw", class: "input", r#type: "password", required: true, name: "password", autocomplete: "current-password", value: "{pw}", oninput: move |e| pw.set(e.value()) }
                    }
                }
                CardFooter {
                    if xtool_only && !xtool { Tip { text: "Signing only (xtool): device builds and installs", button { class: "btn outline sm", r#type: "button", disabled: !ready, onclick: move |_| l2(true), "Sign in xtool only" } } }
                    button { class: "btn sm", r#type: "submit", disabled: !ready, Icon { name: "log-in" } if xtool { "Sign in xtool" } else if a.expired { "Sign in again" } else { "Sign in" } }
                }
            }
        }
    }
}

/// The account's facts: Apple's terms, downloads, the next sign-in, signing (xtool)
#[component]
fn AcctFacts(a: Acct) -> Element {
    let downloads = if a.downloads_ok { "Ready".to_string() } else if !a.signed_in { "Sign-in needed".into() } else if a.expired { "Sign in again".into() } else if a.checking || a.downloads.starts_with("not checked") { "Not checked".into() } else { "Not ready".into() };
    let next = if a.trusted_until.is_empty() { "Password and code".to_string() } else { format!("Password only · No code until {}", a.trusted_until) };
    let signing = if a.signing_ok { a.signing_line.clone() } else { "Not signed in".into() };
    rsx! {
        div { class: "px-4 py-3",
            Facts {
                KV { k: "Apple's terms", v: if a.terms_ok { format!("Agreed {}", a.terms_on) } else { "Not agreed".into() }, tip: a.terms_text.clone() }
                KV { k: "Downloads", v: downloads, tip: if a.downloads_ok { String::new() } else { a.downloads.clone() } }
                if a.signed_in { KV { k: "Next sign-in", v: next, tip: "Apple ends the session after about a day; Download Xcode signs in again" } }
                KV { k: "Signing", v: signing, tip: "xtool: device builds and installs; its sign-in lasts about a year" }
            }
            if let Some(e) = a.signing_error.clone().filter(|_| !a.signing_ok) { div { class: "mt-2", ErrorLine { text: format!("xtool: {e}") } } }
        }
    }
}

/// What a screen reader hears while a sign-in runs (the visible line changes in place)
fn announce(run: &Value) -> String {
    let prompt = &run["waiting"]["code"];
    let choice = &run["waiting"]["choice"];
    if prompt.is_object() {
        let what = if prompt["sent"] == "sms" { "Code texted" } else { "Code needed" };
        if prompt["retry"] == true { format!("Wrong code. {what}") } else { what.to_string() }
    } else if choice.is_object() {
        choice["title"].as_str().unwrap_or("").to_string()
    } else if let Some(e) = run["error"].as_str() {
        e.to_string()
    } else if run.is_object() {
        run["last"].as_str().unwrap_or("Contacting Apple…").to_string()
    } else {
        String::new()
    }
}

/// Says "Signed in" once a sign-in has ended well (the server closes it then)
fn use_signed_in_toast(data: Poll<Value>) {
    let mut was_running = use_signal(|| false);
    use_effect(move || {
        let v = data.data.read();
        let running = v.as_ref().is_some_and(|v| v["run"].is_object() && v["run"]["done"].is_null());
        if *was_running.peek() && v.as_ref().is_some_and(|v| v["run"].is_null()) {
            toast_kind("Signed in to the Apple Account", "success");
        }
        if *was_running.peek() != running {
            was_running.set(running);
        }
    });
}

/// Check: asks Apple again whether the session still works. Busy from the press until the server answers (the answer is
/// the new view, `onanswer`) and while the view says a check runs
#[component]
fn AccountCheck(checking: bool, onanswer: EventHandler<Value>, #[props(default = "btn outline sm".to_string())] class: String, #[props(default)] onpress: EventHandler<()>) -> Element {
    let mut req = use_action(|| async move { api::post("/api/hub/account/check", json!({})).await });
    use_effect(move || match req.value() {
        Some(Ok(v)) => onanswer.call(v.read().clone()),
        Some(Err(e)) => toast_err(e),
        None => {}
    });
    rsx! {
        CheckButton { label: "Check", class, aria_label: "Check the Apple Account", busy: req.pending() || checking,
            onclick: move |_| {
                onpress.call(());
                req.call();
            }
        }
    }
}

/// Settings › Apple Account: the account and what it can do, the sign-in, sign out
#[component]
pub fn AccountSection() -> Element {
    let (data, mut post) = use_account();
    use_signed_in_toast(data);
    let mut want_form = use_signal(|| false);
    // the form for xtool's sign-in alone (Sign in xtool)
    let mut xtool_form = use_signal(|| false);
    let Some(v) = data.get() else { return rsx! { Section { title: "Apple Account", div { class: "p-4", Busy { text: "Checking the Apple Account…" } } } } };
    let a = acct(&v);
    let show_form = a.terms_ok && (!a.signed_in || a.expired || want_form() || xtool_form());
    let xtool_only = a.signed_in && !a.expired && !a.signing_ok;
    let p = EventHandler::new(move |(w, b): (&'static str, Value)| { if w == "login" { want_form.set(false); xtool_form.set(false) } post(w, b) });
    rsx! {
        Section { title: "Apple Account",
            actions: rsx! {
                if a.known && a.error.is_none() && !a.running {
                    if !a.terms_ok { Badge { tone: "warning", "Terms not agreed" } }
                    else if !a.signed_in { Badge { tone: "secondary", "Not signed in" } }
                    else if a.expired { Badge { tone: "warning", "Expired" } }
                }
                Tip { text: "Ask Apple whether the session still works",
                    AccountCheck { checking: a.checking, onanswer: move |v| data.set(v) }
                }
            },
            SrOnly { text: announce(&a.run), live: true }
            if let Some(e) = a.error.clone() { div { class: "px-4 py-3", ErrorLine { text: e } } }
            if a.signed_in {
                Row { icon: (if a.expired { "user-round" } else { "user-round-check" }), title: a.apple_id.clone(), detail: format!("Signed in {}", a.signed_in_on),
                    tip: if a.store == "keyring" { "Kept in the Secret Service keyring" } else { "Kept in a 0600 file in ~/.config/x86sim" },
                    trailing: rsx! {
                        if !show_form && !a.running && xtool_only { Tip { text: "Signing (xtool) with this Apple ID: device builds and installs", button { class: "btn outline sm", r#type: "button", onclick: move |_| xtool_form.set(true), "Sign in xtool" } } }
                        else if !show_form && !a.running { button { class: "btn outline sm", r#type: "button", onclick: move |_| want_form.set(true), "Sign in again" } }
                        Tip { text: "Forgets the session; xtool's sign-in stays", button { class: "btn outline sm", r#type: "button", onclick: move |_| post("logout", json!({})), "Sign out" } }
                    }
                }
            } else if !a.known { div { class: "px-4 py-3", Busy { text: "Checking the Apple Account…" } } }
            if a.known { AcctFacts { a: a.clone() } }
            SignIn { a: a.clone(), post: p, form: show_form, xtool_only, xtool: xtool_form() && !want_form() }
        }
    }
}

/// Develop › Download Xcode: Apple's terms, a sign-in when the download needs one, then the download (and whether to
/// keep the .xip). `onstart(keep)` starts it.
#[component]
pub fn XcodeDialog(xcode: u64, onclose: EventHandler<()>, onstart: EventHandler<bool>) -> Element {
    let (data, mut post) = use_account();
    use_signed_in_toast(data);
    let mut keep = use_signal(|| true);
    // Sign in again pressed while the account is signed in (the form is shown on its own when it is not, or expired)
    let mut want_form = use_signal(|| false);
    // a fresh answer from Apple: is the session still good for downloads
    use_hook(move || post("check", json!({})));
    let v = data.get().unwrap_or_default();
    let a = acct(&v);
    let ready = a.terms_ok && a.signed_in && a.downloads_ok && !a.running;
    let needs_sign_in = a.terms_ok && a.known && !a.checking && !a.running && (!a.signed_in || a.expired || (!a.downloads_ok && want_form()));
    let p = EventHandler::new(move |(w, b): (&'static str, Value)| { if w == "login" { want_form.set(false); } post(w, b) });
    rsx! {
        // not a form itself: the sign-in inside is one. Download is the primary button once it can start (before
        // that the step's own button is: I agree, Sign in)
        Modal { title: "Download Xcode {xcode}", onclose, wide: true,
            footer: rsx! {
                button { class: "btn ghost", r#type: "button", onclick: move |_| onclose.call(()), "Cancel" }
                button { class: if ready { "btn" } else { "btn outline" }, r#type: "button", disabled: !ready, onclick: move |_| { onstart.call(keep()); onclose.call(()); }, Icon { name: "download" } "Download" }
            },
            div { class: "flex flex-col gap-3",
                SrOnly { text: announce(&a.run), live: true }
                if let Some(e) = a.error.clone() { ErrorLine { text: e } }
                // a check of a signed-in account keeps what it shows (Check is busy): the focused Check stays in place
                if a.terms_ok && (!a.known || (a.checking && !a.running && !a.signed_in)) { Busy { text: "Checking the Apple Account…" } }
                else if a.signed_in && a.downloads_ok {
                    Facts {
                        KV { k: "Apple Account", v: a.apple_id.clone() }
                        KV { k: "Downloads", v: "Ready" }
                    }
                } else if a.signed_in && !a.running {
                    Facts {
                        KV { k: "Apple Account", v: a.apple_id.clone() }
                        KV { k: "Downloads", v: if a.expired { "Sign in again" } else { "Not ready" } }
                    }
                    if !a.expired {
                        // one action on the error (Apple's answer usually needs the account fixed on Apple's site,
                        // then a check); signing in again is the account's own action, under it
                        ErrorLine {
                            text: if a.downloads.is_empty() { "Downloads are not ready".to_string() } else { a.downloads.clone() },
                            action: rsx! { AccountCheck { checking: a.checking, class: "btn outline xs", onanswer: move |v| data.set(v), onpress: move |_| want_form.set(false) } }
                        }
                        if !want_form() {
                            div { class: "flex justify-end",
                                button { class: "btn outline sm", r#type: "button", onclick: move |_| want_form.set(true), "Sign in again" }
                            }
                        }
                    }
                }
                div { class: "-mx-5 border-y empty:hidden",
                    SignIn { a: a.clone(), post: p, form: needs_sign_in }
                }
                FormRow { label: "Keep the .xip", for_id: "xip-keep", tip: "In your download folder, for the next SDK build without downloading again",
                    Switch { id: "xip-keep", checked: keep(), onchange: move |b: bool| keep.set(b) }
                }
            }
        }
    }
}
