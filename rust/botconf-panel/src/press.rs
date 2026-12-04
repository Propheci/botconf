//! What pressing a button and answering a question do.

use serde_json::Value;

use botconf::{Catalog, Choices, Kind, Schema, SettingsError};

use crate::{
    ActionCall, Input, Panel, PanelError, PreviewCall, Question, Reaction, Screen, SettingQuestion,
    Viewer,
    edit::{self, Edit},
    input::Unread,
    screens::btn,
    setting::Setting,
    text::{Span, Text},
    token::{Action, Browse, Page, Target},
    tokens::Redeemed,
};

const GONE: &str = "This setting no longer exists";
const NO_CHOICE: &str = "This choice no longer exists";
const LIST_CHANGED: &str = "This list changed";
const OUT_OF_DATE: &str = "This panel is out of date";
const NOT_IN_DRAFT: &str = "This button does not work on a draft";
const NOT_OFFERED: &str = "This action is no longer offered";
const NO_ACTIONS: &str = "This panel runs no actions";
/// Shown when a new entry opens a draft.
pub(crate) const FILL_IN: &str = "📝 Fill in the fields, then 💾 Save";
/// Shown with a preview, until 💾 Save.
pub(crate) const PREVIEWED: &str = "👀 Not saved yet: check, then 💾 Save";

/// Why a button can't do what it says.
enum Problem {
    /// Tell the user.
    Rejected(&'static str),
    /// The button was drawn for a list that has changed: redraw `page`.
    Stale(&'static str, Page),
}

/// Why a button pressed on a draft can't do what it says. The draft is
/// redrawn, so no page is needed.
enum DraftProblem {
    /// Tell the user.
    Rejected(&'static str),
    /// The button was drawn for a list that has changed.
    Stale(&'static str),
}

impl<S: Schema> Panel<S> {
    /// Runs a section action the section still offers, through the host's
    /// handler, and redraws the section with what it said.
    async fn run(
        &self,
        section: String,
        action: String,
        viewer: &Viewer<'_>,
    ) -> Result<Reaction<S>, PanelError> {
        let Some(handler) = self.on_action.clone() else {
            return Err(PanelError::Rejected(NO_ACTIONS.into()));
        };
        let page = Page::Section(section.clone());
        let offered = self
            .actions(&self.store.current(), &section)
            .iter()
            .any(|offered| offered.id == action);
        if !offered {
            return Err(PanelError::Stale {
                notice: NOT_OFFERED.into(),
                screen: self.render(&page, viewer).await,
            });
        }
        let outcome = handler(ActionCall {
            section,
            action,
            actor: viewer.actor.clone(),
        })
        .await;
        let notice = match outcome {
            Ok(text) => text,
            Err(text) => format!("❌ {text}"),
        };
        Ok(Reaction {
            notice: Some(notice),
            ..Reaction::screen(self.render(&page, viewer).await)
        })
    }

    /// A button was pressed: `token` is what it carried.
    pub async fn press(&self, token: &str, viewer: &Viewer<'_>) -> Result<Reaction<S>, PanelError> {
        let redeemed = self
            .tokens
            .redeem(token, self.now())
            .await
            .map_err(PanelError::Tokens)?;
        let action = match redeemed {
            Redeemed::Action(action) => action,
            Redeemed::Expired => {
                return Err(PanelError::Stale {
                    notice: OUT_OF_DATE.into(),
                    screen: self.render(&Page::Home, viewer).await,
                });
            }
            Redeemed::Malformed => {
                return Err(PanelError::Rejected(format!(
                    "This button no longer works; send /{}",
                    self.command
                )));
            }
        };

        match action {
            Action::Close => Ok(Reaction {
                closed: true,
                ..Reaction::screen(self.closed())
            }),
            Action::Open(page, part) => Ok(Reaction::screen(
                self.render_part(&page, part, None, viewer).await,
            )),
            Action::Post(page) => Ok(Reaction {
                post: Some(self.render(&page, viewer).await),
                ..Reaction::none()
            }),
            Action::Ask(target, ask) => {
                let question = SettingQuestion {
                    target,
                    ask,
                    draft: None,
                };
                self.ask(question, &Browse::default(), viewer).await
            }
            Action::Find(target, ask, browse) => {
                let question = SettingQuestion {
                    target,
                    ask,
                    draft: None,
                };
                self.ask(question, &browse, viewer).await
            }
            Action::DataPress(route, action) => self.data_press(route, action, viewer).await,
            Action::DataDo(route, action, choice) => {
                self.data_do(route, action, choice, viewer).await
            }
            Action::InDraft { value, then } => self.press_in_draft(value, *then, viewer).await,
            Action::Run(section, action) => self.run(section, action, viewer).await,
            Action::SaveDraft(target, value) => {
                let catalog = self.store.catalog();
                let setting = Setting::resolve(&catalog, &target)
                    .filter(|setting| setting.field.is_none())
                    .ok_or_else(|| PanelError::Rejected(GONE.into()))?;
                let edit = Edit::Set(setting.key(), value);
                let page = Page::Setting(target);
                if let Some(preview) = self.previewed(&edit, &page, viewer).await {
                    return Ok(preview);
                }
                self.apply(edit, &page, viewer, |error| format!("❌ {error}"))
                    .await
            }
            Action::Confirm(target, value) => {
                // After its preview: stored as shown, without asking again.
                let catalog = self.store.catalog();
                let setting = Setting::resolve(&catalog, &target)
                    .ok_or_else(|| PanelError::Rejected(GONE.into()))?;
                let edit = Edit::Set(setting.key(), value);
                self.apply(edit, &Page::Setting(target), viewer, |error| {
                    format!("❌ {error}")
                })
                .await
            }
            action => {
                let (edit, page) = match self.edit_for(action) {
                    Ok(edit) => edit,
                    Err(Problem::Rejected(problem)) => {
                        return Err(PanelError::Rejected(problem.into()));
                    }
                    Err(Problem::Stale(notice, page)) => {
                        return Err(PanelError::Stale {
                            notice: notice.into(),
                            screen: self.render(&page, viewer).await,
                        });
                    }
                };
                if let Some(draft) = self.draft_instead(&edit, &page, viewer).await {
                    return Ok(draft);
                }
                if let Some(preview) = self.previewed(&edit, &page, viewer).await {
                    return Ok(preview);
                }
                self.apply(edit, &page, viewer, |error| format!("❌ {error}"))
                    .await
            }
        }
    }

    /// Asks `question`, showing the page of its candidates `browse` names.
    async fn ask(
        &self,
        question: SettingQuestion,
        browse: &Browse,
        viewer: &Viewer<'_>,
    ) -> Result<Reaction<S>, PanelError> {
        let catalog = self.store.catalog();
        let Some(setting) = Setting::resolve(&catalog, &question.target) else {
            return Err(PanelError::Rejected(GONE.into()));
        };
        let snapshot = self.store.current();
        Ok(Reaction {
            ask: Some(
                self.question(&snapshot, &setting, question.clone(), browse, viewer)
                    .await,
            ),
            notice: Some("✏️ Waiting for your answer".into()),
            ..Reaction::none()
        })
    }

    /// The reaction to an answer that was not taken: the problem, or the
    /// question asked again with the candidates the answer matches.
    async fn unread(
        &self,
        question: &SettingQuestion,
        unread: Unread,
        viewer: &Viewer<'_>,
    ) -> Result<Reaction<S>, PanelError> {
        match unread {
            Unread::Rejected(problem) => Err(PanelError::Rejected(problem)),
            Unread::Search(query) => {
                let browse = Browse { query, offset: 0 };
                Ok(Reaction {
                    notice: None,
                    ..self.ask(question.clone(), &browse, viewer).await?
                })
            }
        }
    }

    /// A button of a draft's page was pressed: it changes the draft `value`.
    async fn press_in_draft(
        &self,
        value: Value,
        then: Action,
        viewer: &Viewer<'_>,
    ) -> Result<Reaction<S>, PanelError> {
        match then {
            Action::Open(page, part) => {
                let field = matches!(&page, Page::Setting(target) if target.field.is_some());
                let draft = field.then_some(&value);
                Ok(Reaction::screen(
                    self.render_in(&page, draft, part, None, viewer).await,
                ))
            }
            Action::Ask(target, ask) => {
                let question = SettingQuestion {
                    target,
                    ask,
                    draft: Some(value),
                };
                self.ask(question, &Browse::default(), viewer).await
            }
            Action::Find(target, ask, browse) => {
                let question = SettingQuestion {
                    target,
                    ask,
                    draft: Some(value),
                };
                self.ask(question, &browse, viewer).await
            }
            action => match self.draft_edit(&value, action) {
                Ok((form, draft)) => Ok(Reaction::screen(
                    self.render(&Page::Draft(form, draft), viewer).await,
                )),
                Err((DraftProblem::Rejected(problem), _)) => {
                    Err(PanelError::Rejected(problem.into()))
                }
                Err((DraftProblem::Stale(notice), form)) => Err(PanelError::Stale {
                    notice: notice.into(),
                    screen: match form {
                        Some(form) => self.render(&Page::Draft(form, value), viewer).await,
                        None => self.render(&Page::Home, viewer).await,
                    },
                }),
            },
        }
    }

    /// The draft that a field button pressed on the draft `value` makes: the
    /// form's target and its new value. On a problem, the form's target, if
    /// known, to redraw.
    fn draft_edit(
        &self,
        value: &Value,
        action: Action,
    ) -> Result<(Target, Value), (DraftProblem, Option<Target>)> {
        let snapshot = self.store.current();
        let catalog = self.store.catalog();
        let target = match &action {
            Action::Toggle(target, _)
            | Action::ToggleValue(target, _)
            | Action::Pick(target, _)
            | Action::PickValue(target, _)
            | Action::PickRef(target, _)
            | Action::Add(target, _)
            | Action::Remove(target, _)
            | Action::Clear(target) => target.clone(),
            _ => return Err((DraftProblem::Rejected(NOT_IN_DRAFT), None)),
        };
        let setting = Setting::resolve(&catalog, &target)
            .filter(|setting| setting.field.is_some())
            .ok_or((DraftProblem::Rejected(GONE), None))?;
        let form = target
            .parent()
            .ok_or((DraftProblem::Rejected(GONE), None))?;
        let fail = |problem| (problem, Some(form.clone()));
        let changed = || fail(DraftProblem::Stale(LIST_CHANGED));
        let current = setting.value_in(value);
        let nth = |choice: usize| {
            setting
                .kind
                .choices(snapshot.as_ref())
                .into_iter()
                .nth(choice)
                .ok_or_else(|| fail(DraftProblem::Rejected(NO_CHOICE)))
        };

        let field = match action {
            Action::Toggle(_, choice) => {
                if !has_fixed_choices(setting.kind) {
                    return Err(changed());
                }
                Some(toggled(current, Value::String(nth(choice)?.value)))
            }
            Action::ToggleValue(_, item) => {
                if !is_choice(&setting, &snapshot, &item) {
                    return Err(changed());
                }
                Some(toggled(current, item))
            }
            Action::Pick(_, choice) => {
                if !has_fixed_choices(setting.kind) {
                    return Err(changed());
                }
                Some(setting.kind.choice_value(&nth(choice)?.value))
            }
            Action::PickValue(_, picked) => {
                if !is_choice(&setting, &snapshot, &picked) {
                    return Err(changed());
                }
                let Value::String(picked) = picked else {
                    return Err(changed());
                };
                Some(setting.kind.choice_value(&picked))
            }
            Action::PickRef(_, picked) => {
                if !is_single_ref(setting.kind) {
                    return Err(changed());
                }
                Some(picked)
            }
            Action::Add(_, item) => {
                let mut items = list_of(current);
                if !items.contains(&item) {
                    items.push(item);
                }
                Some(Value::Array(items))
            }
            Action::Remove(_, item) => {
                let mut items = list_of(current);
                if !items.contains(&item) {
                    return Err(changed());
                }
                items.retain(|existing| existing != &item);
                Some(Value::Array(items))
            }
            Action::Clear(_) => None,
            _ => unreachable!("matched above"),
        };
        let object = value.as_object().cloned().unwrap_or_default();
        Ok((form, Value::Object(setting.set_in(object, field))))
    }

    /// A draft to show instead of applying `edit`, when `edit` sets a form
    /// (one of its fields, or a new map entry) to a value the store would
    /// refuse: the user then completes it field by field.
    pub(crate) async fn draft_instead(
        &self,
        edit: &Edit,
        page: &Page,
        viewer: &Viewer<'_>,
    ) -> Option<Reaction<S>> {
        let (Edit::Set(key, value), Page::Setting(target)) = (edit, page) else {
            return None;
        };
        let catalog = self.store.catalog();
        let form = match target.field {
            Some(_) => target.parent()?,
            None => target.clone(),
        };
        let setting = Setting::resolve(&catalog, &form)?;
        if setting.field.is_some() || !matches!(setting.kind, Kind::Form(_)) {
            return None;
        }
        let reason = match self.store.check(key, value.clone()).await {
            Err(SettingsError::InvalidValue { reason, .. }) => reason,
            _ => return None,
        };
        let is_new = self
            .store
            .current()
            .value(key)
            .is_none_or(|value| value.is_null());
        let notice = if is_new {
            FILL_IN.to_string()
        } else {
            format!("📝 Not saved yet: {reason}")
        };
        let page = Page::Draft(form, value.clone());
        Some(Reaction {
            notice: Some(notice.clone()),
            ..Reaction::screen(self.render_part(&page, 0, Some(&notice), viewer).await)
        })
    }

    /// The host's preview to show instead of applying `edit` (see
    /// [`Panel::preview`]), when `edit` sets a value the store would take and
    /// the host describes it: 💾 Save stores it as shown, ✖️ Cancel goes back
    /// to `page`.
    pub(crate) async fn previewed(
        &self,
        edit: &Edit,
        page: &Page,
        viewer: &Viewer<'_>,
    ) -> Option<Reaction<S>> {
        let previewer = self.preview.clone()?;
        let (Edit::Set(key, value), Page::Setting(target)) = (edit, page) else {
            return None;
        };
        // A refused value gets the store's error, not a preview of it.
        self.store.check(key, value.clone()).await.ok()?;
        let described = previewer(PreviewCall {
            key: key.clone(),
            value: value.clone(),
            actor: viewer.actor.clone(),
        })
        .await?;
        let title = {
            let catalog = self.store.catalog();
            Setting::resolve(&catalog, target)?.title()
        };
        let mut text = Text::new();
        text.push(Span::bold(title))
            .push_plain(format!("\n\n{described}"));
        let rows = vec![
            vec![btn(
                "💾 Save",
                Action::Confirm(target.clone(), value.clone()),
            )],
            vec![btn("✖️ Cancel", Action::open(page.clone()))],
        ];
        Some(Reaction {
            notice: Some(PREVIEWED.into()),
            ..Reaction::screen(Screen {
                text,
                rows: self.issue_rows(rows, viewer.limits).await,
            })
        })
    }

    /// The user answered `question`.
    pub async fn answer(
        &self,
        question: &Question,
        input: Input,
        viewer: &Viewer<'_>,
    ) -> Result<Reaction<S>, PanelError> {
        match question {
            Question::Setting(question) => self.answer_setting(question, input, viewer).await,
            Question::Data(question) => self.data_answer(question, input, viewer).await,
        }
    }

    /// The user answered a question about a setting.
    async fn answer_setting(
        &self,
        question: &SettingQuestion,
        input: Input,
        viewer: &Viewer<'_>,
    ) -> Result<Reaction<S>, PanelError> {
        let catalog = self.store.catalog();
        let Some(setting) = Setting::resolve(&catalog, &question.target) else {
            return Err(PanelError::Stale {
                notice: GONE.into(),
                screen: self.render(&Page::Home, viewer).await,
            });
        };
        if let Some(draft) = &question.draft {
            // An answer on a draft changes the draft.
            let Some(form) = question.target.parent().filter(|_| setting.field.is_some()) else {
                return Err(PanelError::Rejected(NOT_IN_DRAFT.into()));
            };
            if input == Input::Cancel {
                return Ok(Reaction {
                    notice: Some("Cancelled".into()),
                    ..Reaction::screen(self.render(&Page::Draft(form, draft.clone()), viewer).await)
                });
            }
            return match self
                .read_into_draft(&setting, question, draft, input, viewer)
                .await
            {
                Ok(draft) => Ok(Reaction::screen(
                    self.render(&Page::Draft(form, draft), viewer).await,
                )),
                Err(unread) => self.unread(question, unread, viewer).await,
            };
        }

        let page = Page::Setting(question.target.clone());
        if input == Input::Cancel {
            return Ok(Reaction {
                notice: Some("Cancelled".into()),
                ..Reaction::screen(self.render(&page, viewer).await)
            });
        }

        let snapshot = self.store.current();
        match self
            .read(&snapshot, &setting, question, input, viewer)
            .await
        {
            Ok((edit, page)) => {
                if let Some(draft) = self.draft_instead(&edit, &page, viewer).await {
                    return Ok(draft);
                }
                if let Some(preview) = self.previewed(&edit, &page, viewer).await {
                    return Ok(preview);
                }
                self.apply(edit, &page, viewer, |error| error.to_string())
                    .await
            }
            Err(unread) => self.unread(question, unread, viewer).await,
        }
    }

    /// Applies `edit` and shows `page` with the outcome. A rejected change is
    /// described by `rejected`.
    async fn apply(
        &self,
        edit: Edit,
        page: &Page,
        viewer: &Viewer<'_>,
        rejected: impl Fn(&SettingsError) -> String,
    ) -> Result<Reaction<S>, PanelError> {
        match edit::apply(&self.store, edit, viewer.actor.clone()).await {
            Ok(applied) => Ok(Reaction {
                screen: Some(
                    self.render_part(page, 0, Some(&applied.notice), viewer)
                        .await,
                ),
                notice: Some(applied.notice),
                change: applied.change,
                ..Reaction::none()
            }),
            Err(error @ SettingsError::Storage(_)) => Err(PanelError::Storage(error)),
            Err(error) => Err(PanelError::Rejected(rejected(&error))),
        }
    }

    pub(crate) fn closed(&self) -> Screen {
        Screen {
            text: Text::plain(format!(
                "Settings closed; send /{} to open them again.",
                self.command
            )),
            rows: Vec::new(),
        }
    }

    /// The edit a button makes, and the page to show afterwards.
    fn edit_for(&self, action: Action) -> Result<(Edit, Page), Problem> {
        let snapshot = self.store.current();
        let catalog = self.store.catalog();
        let resolve = |target| resolve(&catalog, target);
        let changed = |target: &Target| Problem::Stale(LIST_CHANGED, Page::Setting(target.clone()));

        let (target, edit) = match action {
            Action::Reload => return Ok((Edit::Reload, Page::Home)),
            Action::Toggle(target, choice) => {
                let setting = resolve(&target)?;
                if !has_fixed_choices(setting.kind) {
                    return Err(changed(&target));
                }
                let choice = setting
                    .kind
                    .choices(snapshot.as_ref())
                    .into_iter()
                    .nth(choice)
                    .ok_or(Problem::Rejected(NO_CHOICE))?;
                let edit = toggle(&setting, &snapshot, Value::String(choice.value));
                (target, edit)
            }
            Action::ToggleValue(target, item) => {
                let setting = resolve(&target)?;
                if !is_choice(&setting, &snapshot, &item) {
                    return Err(changed(&target));
                }
                let edit = toggle(&setting, &snapshot, item);
                (target, edit)
            }
            Action::Pick(target, choice) => {
                let setting = resolve(&target)?;
                if !has_fixed_choices(setting.kind) {
                    return Err(changed(&target));
                }
                let choice = setting
                    .kind
                    .choices(snapshot.as_ref())
                    .into_iter()
                    .nth(choice)
                    .ok_or(Problem::Rejected(NO_CHOICE))?;
                return pick(&setting, &snapshot, &target, &choice.value);
            }
            Action::PickValue(target, value) => {
                let setting = resolve(&target)?;
                if !is_choice(&setting, &snapshot, &value) {
                    return Err(changed(&target));
                }
                let Value::String(value) = value else {
                    return Err(changed(&target));
                };
                return pick(&setting, &snapshot, &target, &value);
            }
            Action::PickRef(target, item) => {
                let setting = resolve(&target)?;
                if !is_single_ref(setting.kind) {
                    return Err(changed(&target));
                }
                let edit = setting.set(&snapshot, Some(item));
                (target, edit)
            }
            Action::Add(target, item) => {
                let setting = resolve(&target)?;
                let edit = setting.change_list(&snapshot, vec![item], None);
                (target, edit)
            }
            Action::Remove(target, item) => {
                let setting = resolve(&target)?;
                let listed = matches!(
                    setting.value(&snapshot),
                    Some(Value::Array(items)) if items.contains(&item)
                );
                if !listed {
                    return Err(changed(&target));
                }
                let edit = setting.change_list(&snapshot, Vec::new(), Some(item));
                (target, edit)
            }
            Action::Clear(target) => {
                let setting = resolve(&target)?;
                let edit = setting.set(&snapshot, None);
                (target, edit)
            }
            Action::Reset(target) => {
                let key = resolve(&target)?.key();
                (target, Edit::Reset(key))
            }
            Action::Delete(target) => {
                let key = resolve(&target)?.key();
                let parent = target.parent().ok_or(Problem::Rejected(GONE))?;
                return Ok((Edit::DeleteEntry(key), Page::Setting(parent)));
            }
            Action::Open(..)
            | Action::Post(_)
            | Action::Ask(..)
            | Action::Find(..)
            | Action::Close
            | Action::InDraft { .. }
            | Action::SaveDraft(..)
            | Action::Confirm(..)
            | Action::Run(..)
            | Action::DataPress(..)
            | Action::DataDo(..) => unreachable!("handled by press"),
        };
        Ok((edit, Page::Setting(target)))
    }
}

/// The setting `target` refers to.
fn resolve<'a>(catalog: &'a Catalog, target: &'a Target) -> Result<Setting<'a>, Problem> {
    Setting::resolve(catalog, target).ok_or(Problem::Rejected(GONE))
}

/// Whether a setting holds one reference, which `PickRef` sets.
fn is_single_ref(kind: &Kind) -> bool {
    matches!(kind, Kind::Ref { many: false, .. })
}

/// Whether the choices a setting offers are compiled in, so that buttons may
/// pick them by position.
fn has_fixed_choices(kind: &Kind) -> bool {
    match kind {
        Kind::OneOf { choices, .. } | Kind::SetOf { choices, .. } => {
            matches!(choices, Choices::Fixed(_))
        }
        Kind::Map {
            names: Some(names), ..
        } => matches!(names, Choices::Fixed(_)),
        Kind::Number { .. } => true,
        _ => false,
    }
}

/// Whether `value` is one of the setting's current choices.
fn is_choice<S: Schema>(
    setting: &Setting<'_>,
    snapshot: &botconf::Snapshot<S>,
    value: &Value,
) -> bool {
    setting
        .kind
        .choices(snapshot)
        .iter()
        .any(|choice| value.as_str() == Some(choice.value.as_str()))
}

/// Adds `item` to the list, or removes it if it is there.
fn toggle<S: Schema>(setting: &Setting<'_>, snapshot: &botconf::Snapshot<S>, item: Value) -> Edit {
    let listed = matches!(
        setting.value(snapshot),
        Some(Value::Array(items)) if items.contains(&item)
    );
    if listed {
        setting.change_list(snapshot, Vec::new(), Some(item))
    } else {
        setting.change_list(snapshot, vec![item], None)
    }
}

/// Picks the choice `value`: the value of a setting, or a new map entry
/// named after it.
fn pick<S: Schema>(
    setting: &Setting<'_>,
    snapshot: &botconf::Snapshot<S>,
    target: &Target,
    value: &str,
) -> Result<(Edit, Page), Problem> {
    if let Kind::Map { value: entry, .. } = setting.kind {
        let empty = entry
            .empty_value()
            .ok_or(Problem::Rejected("This entry must be typed in; use ➕ Add"))?;
        let key = format!("{}.{value}", setting.key());
        return Ok((Edit::Set(key, empty), Page::Setting(target.entry(value))));
    }
    let picked = setting.kind.choice_value(value);
    Ok((
        setting.set(snapshot, Some(picked)),
        Page::Setting(target.clone()),
    ))
}

/// The items of a list value.
fn list_of(value: Option<Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

/// The list `value` with `item` added, or removed if it is there.
fn toggled(value: Option<Value>, item: Value) -> Value {
    let mut items = list_of(value);
    if items.contains(&item) {
        items.retain(|existing| existing != &item);
    } else {
        items.push(item);
    }
    Value::Array(items)
}
