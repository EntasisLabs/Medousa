//! Pull requests in Reviews: their section of the queue, and the open one in
//! the same shapes Forge reviews use.
use super::super::hosted::{Lens, Lookup, Write};
use super::*;
use medousa_types::HostedReview;

/// The provider's section under Forge's, with its inbox as a quiet menu.
pub(super) fn queue(w: &mut World, q: Entity, s: &mut State) {
    let Some(provider) = s.hosted.provider.clone() else {
        if !s.hosted.checked {
            return;
        }
        let head = line(w, q, 4.);
        let e = styled(w, head, "GitHub", Typography::Caption, Token::Tertiary);
        visual::section_heading(w, e);
        let note = if s.hosted.error.is_empty() {
            "Connect GitHub to review pull requests here.".to_owned()
        } else {
            s.hosted.error.clone()
        };
        caption(w, q, &note);
        button(w, q, s, "Set up in Accounts", Action::HostedAccounts, true);
        return;
    };
    let searching = !s.query.trim().is_empty();
    // What Up next already shows isn't listed twice.
    let waiting: HashSet<String> = if s.filter == 2 {
        HashSet::new()
    } else {
        up_next(s)
            .into_iter()
            .filter_map(|(n, ..)| match n {
                Next::Hosted(key) => Some(key),
                Next::Forge(_) => None,
            })
            .collect()
    };
    let shown: Vec<_> = filtered(s)
        .into_iter()
        .filter(|r| !waiting.contains(&data::key(&r.reference)))
        .collect();
    // Another inbox or a repository was chosen to be looked at.
    let chosen = s.hosted.repository.is_some() || s.hosted.folder != data::Folder::ReviewRequested;
    let (open, head) = group(w, q, s, &provider.label, shown.len(), chosen);
    spacer(w, head);
    let inbox = match &s.hosted.repository {
        Some(repository) => repository.clone(),
        None => s.hosted.folder.label().to_owned(),
    };
    let id = next();
    let mut props = ButtonProps::new(format!("{inbox}  ⌄"), HostIntent::Command(id));
    props.variant = controls::ButtonVariant::Quiet;
    props.name = Some(format!("{} inbox", provider.label));
    let h = controls::Button::mount(w, head, UiId(id), props).unwrap();
    w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(24.);
    w.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 2.,
            min: 24.,
            max: 150.,
        },
    );
    w.insert(
        h.label,
        rndr_ui::UiStyle {
            typography: Some(Typography::Caption),
            foreground: Some(Token::Secondary.into()),
            ..Default::default()
        },
    );
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    s.hosted.folder_button = Some(h.root);
    s.actions.insert(id, Action::HostedFolderMenu);
    gutter(w, head);
    // A pasted link or owner/name in the search opens from here.
    let query = s.query.trim().to_owned();
    if let Some(lookup) = data::lookup_kind(s, &query) {
        let label = match lookup {
            Lookup::Url(_) => "Open this pull request".to_owned(),
            Lookup::Repository(ref r) => format!("Pull requests in {r}"),
        };
        nav(
            w,
            q,
            s,
            &label,
            Action::HostedLookup(query.clone()),
            false,
            Some("Open".into()),
        );
    }
    if !open && !searching {
        if !s.hosted.error.is_empty() {
            caption(w, q, &s.hosted.error);
        }
        return;
    }
    for review in &shown {
        row(w, q, s, review);
    }
    if !s.hosted.error.is_empty() {
        caption(w, q, &s.hosted.error);
    } else if shown.is_empty() && s.hosted.listing() {
        placeholder(w, q, "Loading pull requests…", 3);
    } else if shown.is_empty() {
        caption(
            w,
            q,
            if searching {
                "No matching pull requests."
            } else {
                "Nothing else here."
            },
        );
    }
    if s.hosted.next.is_some() && !searching {
        button(
            w,
            q,
            s,
            if s.hosted.listing() {
                "Loading…"
            } else {
                "Load more"
            },
            Action::HostedMore,
            !s.hosted.listing(),
        );
    }
}
/// One pull request in the queue: its title, and where it lives.
pub(super) fn row(w: &mut World, q: Entity, s: &mut State, review: &HostedReview) {
    let key = data::key(&review.reference);
    let meta = format!(
        "{} #{}",
        data::short_repository(&review.reference),
        review.reference.native_id
    );
    let selected = s.hosted.open_key().as_deref() == Some(key.as_str());
    let meta = if !selected && s.seen.updated(&key, &review.updated_at) {
        format!("Updated · {meta}")
    } else {
        meta
    };
    let row = nav(
        w,
        q,
        s,
        &review.title,
        Action::HostedOpen(key.clone()),
        selected,
        Some(meta),
    );
    super::super::flip::key(w, row, format!("row:{}hosted:{key}", s.shelf));
    let url = review.url.clone();
    menus::attach(w, row, move |_| {
        let (open, new, beside) = (key.clone(), key.clone(), key.clone());
        let url = url.clone();
        Menu::default()
            .item("Open", move |w| run(w, Action::HostedOpen(open)))
            .item("Open in new tab", move |w| {
                run(w, Action::OpenNew(Next::Hosted(new)))
            })
            .item("Open beside", move |w| {
                run(w, Action::OpenBeside(Next::Hosted(beside)))
            })
            .item("Copy link", move |w| menus::copy(w, url))
    });
}
fn filtered(s: &State) -> Vec<HostedReview> {
    let query = s.query.to_lowercase();
    // A link or owner/name is a lookup, not a filter.
    let query = if data::lookup_kind(s, &s.query).is_some() {
        String::new()
    } else {
        query.trim().to_owned()
    };
    s.hosted
        .rows
        .iter()
        .filter(|r| data::matches(r, &query))
        .filter(|r| match s.filter {
            1 => matches!(r.state.as_str(), "open" | "draft"),
            2 => !matches!(r.state.as_str(), "open" | "draft"),
            _ => true,
        })
        .cloned()
        .collect()
}

fn state_name(state: &str) -> String {
    let mut c = state.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The open pull request: the Forge detail's shapes, its own lenses.
pub(super) fn detail(w: &mut World, p: Entity, form: Entity, s: &mut State) {
    let Some(review) = s.hosted.open.clone() else {
        return;
    };
    let writing = s.hosted.writing.is_some();
    caption(
        w,
        p,
        &format!(
            "{}  /  {} #{}",
            s.hosted
                .provider
                .as_ref()
                .map_or("GitHub", |p| p.label.as_str()),
            review.reference.repository,
            review.reference.native_id
        ),
    );
    let tabs = line(w, p, 2.);
    w.get_mut::<Align>(tabs).unwrap().items = Items::End;
    let lens = s.hosted.lens;
    let files = s.hosted.files.clone();
    let count = files
        .as_ref()
        .map_or(review.changed_files as usize, Vec::len);
    for (label, value) in [
        ("Summary".to_owned(), Lens::Summary),
        (format!("Changes  {count}"), Lens::Changes),
        ("Discussion".to_owned(), Lens::Discussion),
        ("Checks".to_owned(), Lens::Checks),
    ] {
        tab(w, tabs, s, &label, Action::HostedLens(value), lens == value);
    }
    spacer(w, tabs);
    ask_button(w, tabs, s, "Ask Medousa about this pull request · A");
    let id = next();
    let h = visual::icon_action(
        w,
        tabs,
        id,
        Icon::Ellipsis,
        "Pull request actions",
        !writing,
    );
    s.hosted.more_button = Some(h.root);
    s.actions.insert(id, Action::HostedMenu);
    gutter(w, tabs);
    visual::rule(w, p);
    if !s.hosted.message.is_empty() {
        caption(w, p, &s.hosted.message);
    }
    match lens {
        Lens::Summary => summary(w, p, s, &review),
        Lens::Changes => changes(w, p, s),
        Lens::Discussion => discussion(w, p, s),
        Lens::Checks => checks(w, p, s),
    }
    answer(w, form, s, &review);
}

fn summary(w: &mut World, p: Entity, s: &mut State, review: &HostedReview) {
    let wide = w.resource::<Viewport>().map_or(1200., |v| v.width) >= 1100. && !s.split;
    let content = panel(
        w,
        p,
        Layout {
            width: Size::Fill,
            height: Size::Hug,
            gap: 32.,
            ..if wide {
                Layout::row()
            } else {
                Layout::column()
            }
        },
    );
    let article = column(w, content);
    w.get_mut::<Layout>(article).unwrap().gap = 14.;
    let title = text(w, article, &review.title, Typography::Title).unwrap();
    w.get_mut::<Layout>(title).unwrap().width = Size::Fill;
    w.get_mut::<Label>(title).unwrap().overflow = TextOverflow::Wrap;
    let byline = line(w, article, 10.);
    w.insert(byline, Wrap { line_gap: 6. });
    if !review.author.is_empty() {
        glyph(w, byline, Icon::User, Token::Tertiary);
        let e = styled(
            w,
            byline,
            &review.author,
            Typography::Caption,
            Token::Secondary,
        );
        fitted(w, e, 240.);
    }
    let e = styled(
        w,
        byline,
        &state_name(&review.state),
        Typography::Caption,
        Token::Secondary,
    );
    fitted(w, e, 120.);
    let e = styled(
        w,
        byline,
        &visual::relative_day_str(&review.updated_at),
        Typography::Caption,
        Token::Secondary,
    );
    fitted(w, e, 120.);
    let chip = panel(
        w,
        byline,
        Layout {
            width: Size::Hug,
            height: Size::Hug,
            padding: 4.,
            ..Layout::row()
        },
    );
    visual::plane(w, chip, visual::raised());
    let e = styled(
        w,
        chip,
        &format!("{} → {}", review.head_branch, review.base_branch),
        Typography::Code,
        Token::Secondary,
    );
    fitted(w, e, 420.);
    w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
    since(w, article, s, review);
    let section = column(w, article);
    w.get_mut::<Layout>(section).unwrap().gap = 6.;
    heading(w, section, "Description");
    let body = review.body.trim();
    if body.is_empty() {
        caption(w, section, "No description.");
    } else {
        description(w, section, body);
    }
    let meta = column(w, content);
    w.get_mut::<Layout>(meta).unwrap().gap = 14.;
    if wide {
        w.get_mut::<Layout>(meta).unwrap().width = Size::Px(240.);
    }
    // Changes, as Forge's side column shows them.
    let head = line(w, meta, 8.);
    let e = styled(w, head, "Changes", Typography::Caption, Token::Tertiary);
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    let e = styled(
        w,
        head,
        &format!(
            "{} {}",
            review.changed_files,
            if review.changed_files == 1 {
                "file"
            } else {
                "files"
            }
        ),
        Typography::Caption,
        Token::Tertiary,
    );
    fitted(w, e, 90.);
    let counts = line(w, meta, 8.);
    for (value, tone) in [
        (format!("+{}", review.additions), Token::SuccessText),
        (format!("−{}", review.deletions), Token::DangerText),
    ] {
        let e = styled(w, counts, &value, Typography::Caption, tone);
        fitted(w, e, 80.);
    }
    let id = next();
    visual::icon_action(w, counts, id, Icon::ArrowUpRight, "Browse changes", true);
    s.actions.insert(id, Action::HostedLens(Lens::Changes));
    visual::rule(w, meta);
    let section = column(w, meta);
    w.get_mut::<Layout>(section).unwrap().gap = 6.;
    styled(w, section, "Checks", Typography::Caption, Token::Tertiary);
    let (icon, tone, label) = match &s.hosted.checks {
        None if s.hosted.failed.contains_key("checks") => (
            Icon::CircleAlert,
            Token::Secondary,
            "Checks unavailable".to_owned(),
        ),
        None => (Icon::Clock, Token::Secondary, "Loading checks…".to_owned()),
        Some(c) if c.is_empty() => (Icon::Circle, Token::Secondary, "No checks".to_owned()),
        Some(c) => {
            let failed = c
                .iter()
                .filter(|c| check_tone(c) == Token::DangerText)
                .count();
            let running = c.iter().filter(|c| c.conclusion.is_none()).count();
            if failed > 0 {
                (
                    Icon::CircleAlert,
                    Token::DangerText,
                    format!("{failed} of {} failed", c.len()),
                )
            } else if running > 0 {
                (
                    Icon::Clock,
                    Token::WarningText,
                    format!("{running} running"),
                )
            } else {
                (
                    Icon::CircleCheck,
                    Token::SuccessText,
                    format!("{} passed", c.len()),
                )
            }
        }
    };
    let row = line(w, section, 6.);
    glyph(w, row, icon, tone);
    let e = styled(w, row, &label, Typography::Label, tone);
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    if review.merge_conflicts == Some(true) {
        let row = line(w, section, 6.);
        glyph(w, row, Icon::CircleAlert, Token::WarningText);
        styled(
            w,
            row,
            "Has merge conflicts",
            Typography::Label,
            Token::WarningText,
        );
    }
    if !review.requested_reviewers.is_empty() {
        visual::rule(w, meta);
        let section = column(w, meta);
        w.get_mut::<Layout>(section).unwrap().gap = 4.;
        styled(
            w,
            section,
            "Reviewers",
            Typography::Caption,
            Token::Tertiary,
        );
        for person in &review.requested_reviewers {
            styled(w, section, person, Typography::Label, Token::Text);
        }
    }
    if !review.labels.is_empty() {
        visual::rule(w, meta);
        let section = column(w, meta);
        w.get_mut::<Layout>(section).unwrap().gap = 4.;
        styled(w, section, "Labels", Typography::Caption, Token::Tertiary);
        let names: Vec<_> = review.labels.iter().map(|l| l.name.as_str()).collect();
        reading(w, section, &names.join(", "));
    }
    gutter(w, content);
}

/// The author's markdown as formatted text. Nothing in it is fetched.
fn description(w: &mut World, p: Entity, body: &str) {
    let view = markdown_view(w, body);
    set_parent(w, view, p);
    w.remove::<Scroll>(view);
    *w.get_mut::<Layout>(view).unwrap() = Layout {
        width: Size::Fill,
        height: Size::Hug,
        padding: 0.,
        ..Layout::column()
    };
    w.insert(
        view,
        rndr_ui::UiStyle {
            typography: Some(Typography::Secondary),
            ..Default::default()
        },
    );
    // Labels inset their text; pull the blocks back so the words start
    // under the heading, as the Forge summary's do.
    w.insert(
        view,
        rndr_core::Padding {
            top: 0.,
            right: 0.,
            bottom: 0.,
            left: -rndr_core::TEXT_ORIGIN_X,
        },
    );
    visual::transparent_plane(w, view);
    if let Some(m) = w.get_mut::<MarkdownView>(view) {
        m.set_follow(false);
    }
}

fn check_tone(c: &medousa_types::HostedReviewCheck) -> Token {
    match c.conclusion.as_deref() {
        Some("success" | "neutral" | "skipped") => Token::SuccessText,
        Some("failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure") => {
            Token::DangerText
        }
        Some(_) => Token::Secondary,
        None => Token::WarningText,
    }
}

/// What moved since you last read this pull request, once its files are in.
fn since(w: &mut World, p: Entity, s: &State, review: &HostedReview) {
    if let Some(files) = &s.hosted.files {
        let shapes = data::shapes(files);
        since_line(
            w,
            p,
            s,
            &data::key(&review.reference),
            &review.head_revision,
            &shapes,
        );
    }
}
fn changes(w: &mut World, p: Entity, s: &mut State) {
    let Some(files) = s.hosted.files.clone() else {
        match s.hosted.failed.get("files") {
            Some(e) => caption(w, p, &format!("Couldn't read the changed files. {e}")),
            None => placeholder(w, p, "Loading changed files…", 4),
        }
        return;
    };
    let tools = line(w, p, 4.);
    let e = styled(
        w,
        tools,
        &file_count(s, files.len()),
        Typography::Caption,
        Token::Tertiary,
    );
    w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
    if let Some(review) = s.hosted.open.clone() {
        since(w, tools, s, &review);
    }
    gutter(w, tools);
    let list = column(w, p);
    w.get_mut::<Layout>(list).unwrap().gap = 0.;
    for file in &files {
        let open = s.hosted.expanded.contains(&file.path);
        let section = column(w, list);
        w.get_mut::<Layout>(section).unwrap().gap = if open { 8. } else { 0. };
        visual::rule(w, section);
        let header = line(w, section, 2.);
        let mut value = json!({
            "path": file.path,
            "lines_added": file.additions,
            "lines_removed": file.deletions,
        });
        if let Some(review) = s.hosted.open.clone() {
            let shape = super::super::seen::shape(&file.status, file.additions, file.deletions);
            decorate(
                s,
                &data::key(&review.reference),
                &review.head_revision,
                &mut value,
                &shape,
            );
        }
        let viewed = value["viewed"] == true;
        file_header(
            w,
            header,
            s,
            &value,
            open,
            Action::HostedFile(file.path.clone()),
        );
        viewed_toggle(w, header, s, &file.path, viewed);
        let path = file.path.clone();
        menus::attach(w, header, move |_| {
            let (ask, copy) = (path.clone(), path.clone());
            Menu::default()
                .item("Ask Medousa about this file", move |w| {
                    run(w, Action::Ask(Some(ask)))
                })
                .item("Copy path", move |w| menus::copy(w, copy))
        });
        gutter(w, header);
        if !open {
            continue;
        }
        match s.hosted.diffs.get(&file.path).cloned() {
            None => placeholder(w, section, "Loading diff…", 3),
            Some(Err(e)) => caption(w, section, &e),
            Some(Ok(value)) => {
                if value["hunks"].as_array().is_none_or(|h| h.is_empty()) {
                    caption(w, section, "No text changes.");
                    continue;
                }
                let count: usize = value["hunks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|h| 1 + h["lines"].as_array().map_or(0, Vec::len))
                    .sum();
                let maximum =
                    (w.resource::<Viewport>().map_or(850., |v| v.height) - 480.).clamp(180., 360.);
                let height =
                    (count as f32 * crate::diff_presentation::row_height(w) + 12.).min(maximum);
                let holder = panel(
                    w,
                    section,
                    Layout {
                        width: Size::Fill,
                        height: Size::Px(height),
                        ..Layout::column()
                    },
                );
                crate::diff_presentation::mount(
                    w,
                    holder,
                    UiId(next()),
                    format!("Changes to {}", file.path),
                    &value,
                )
                .unwrap();
            }
        }
    }
}

fn discussion(w: &mut World, p: Entity, s: &mut State) {
    let Some(entries) = s.hosted.discussion.clone() else {
        match s.hosted.failed.get("discussion") {
            Some(e) => caption(w, p, &format!("Couldn't read the discussion. {e}")),
            None => placeholder(w, p, "Loading discussion…", 4),
        }
        return;
    };
    if entries.is_empty() {
        caption(w, p, "No comments yet.");
        return;
    }
    for entry in entries.iter().filter(|e| !e.body.trim().is_empty()) {
        let item = column(w, p);
        w.get_mut::<Layout>(item).unwrap().gap = 4.;
        let head = line(w, item, 8.);
        let e = styled(w, head, &entry.author, Typography::Emphasis, Token::Text);
        fitted(w, e, 240.);
        let mut meta = visual::relative_day_str(&entry.created_at);
        if let Some(path) = &entry.path {
            meta = match entry.line {
                Some(line) => format!("{meta} · {path}:{line}"),
                None => format!("{meta} · {path}"),
            };
        }
        let e = styled(w, head, &meta, Typography::Caption, Token::Secondary);
        w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
        w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
        reading(w, item, entry.body.trim());
        visual::rule(w, item);
    }
}

fn checks(w: &mut World, p: Entity, s: &mut State) {
    let Some(checks) = s.hosted.checks.clone() else {
        match s.hosted.failed.get("checks") {
            Some(e) => caption(w, p, &format!("Couldn't read the checks. {e}")),
            None => placeholder(w, p, "Loading checks…", 3),
        }
        return;
    };
    if checks.is_empty() {
        caption(w, p, "No checks ran on this revision.");
        return;
    }
    let list = column(w, p);
    w.get_mut::<Layout>(list).unwrap().gap = 0.;
    for check in &checks {
        let row = line(w, list, 10.);
        w.get_mut::<Layout>(row).unwrap().min_height = 36.;
        let tone = check_tone(check);
        let icon = match tone {
            Token::SuccessText => Icon::CircleCheck,
            Token::DangerText => Icon::CircleX,
            Token::WarningText => Icon::Clock,
            _ => Icon::Circle,
        };
        glyph(w, row, icon, tone);
        let e = styled(w, row, &check.name, Typography::Label, Token::Text);
        w.get_mut::<Layout>(e).unwrap().width = Size::Fill;
        w.get_mut::<Label>(e).unwrap().overflow = TextOverflow::Ellipsis;
        let status = check
            .conclusion
            .as_deref()
            .unwrap_or(check.status.as_str())
            .replace('_', " ");
        let e = styled(w, row, &status, Typography::Caption, Token::Secondary);
        fitted(w, e, 120.);
        if let Some(url) = check.url.clone().filter(|u| u.starts_with("https://")) {
            let id = next();
            visual::icon_action(w, row, id, Icon::ExternalLink, "Open check", true);
            s.actions.insert(id, Action::HostedLink(url));
        }
        gutter(w, row);
        visual::rule(w, list);
    }
}

/// The composer-shaped card: a comment, then the answers this account may give.
fn answer(w: &mut World, form: Entity, s: &mut State, review: &HostedReview) {
    let can = |action: &str| review.actions.iter().any(|a| a == action);
    if !can("comment") && !can("approve") && !can("request_changes") && s.hosted.confirm.is_none() {
        return;
    }
    let writing = s.hosted.writing.is_some();
    let card = decision_card(w, form, s, s.hosted.confirm.is_some());
    if let Some(write) = s.hosted.confirm.clone() {
        heading(w, card, &write.question());
        let words = s.draft.body.trim().to_owned();
        let detail = match write {
            Write::Merge(_) => format!(
                "Merges {} into {} at the revision you're reading.",
                review.head_branch, review.base_branch
            ),
            Write::State(_) => String::new(),
            _ if words.is_empty() => "Without a message.".into(),
            _ => words,
        };
        if !detail.is_empty() {
            caption(w, card, &detail);
        }
        let bar = controls_line(w, card);
        spacer(w, bar);
        button(w, bar, s, "Cancel", Action::HostedCancel, !writing);
        button(w, bar, s, "Confirm", Action::HostedSend, !writing);
        return;
    }
    let body = prompt(w, card, "Leave a comment", &s.draft.body, 48.);
    visual::transparent_plane(w, body);
    s.body = Some(body);
    let bar = controls_line(w, card);
    if writing {
        let e = styled(
            w,
            bar,
            "Sending once…",
            Typography::Caption,
            Token::Secondary,
        );
        fitted(w, e, 160.);
    }
    spacer(w, bar);
    if can("comment") {
        button(
            w,
            bar,
            s,
            "Comment",
            Action::HostedAsk(Write::Comment),
            !writing,
        );
    }
    if can("request_changes") {
        button(
            w,
            bar,
            s,
            "Request changes",
            Action::HostedAsk(Write::RequestChanges),
            !writing,
        );
    }
    if can("approve") {
        button(
            w,
            bar,
            s,
            "Approve",
            Action::HostedAsk(Write::Approve),
            !writing,
        );
    }
}
