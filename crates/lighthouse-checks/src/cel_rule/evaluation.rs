//! The judgments of one file: what each frame of a check reads, and the
//! diagnostics it reports.

use std::{cell::LazyCell, path::Path};

use lighthouse_plugin::{Documents, Text};

use super::*;

impl Evaluation<'_> {
    pub(super) fn check_file(&self, ctx: &Context) -> Result<Vec<Diagnostic>, PluginError> {
        let Some((file, text)) = ctx.file else {
            return Ok(Vec::new());
        };
        if self.rule.select != SubjectKind::File && self.rule.variables.needs.request_file() {
            self.shared.request().set_file(self.file_value(file, text));
        }
        let symbols = matches!(
            self.rule.select,
            SubjectKind::Symbol | SubjectKind::Function | SubjectKind::Test | SubjectKind::Event
        );
        if !symbols && self.focus.is_some_and(|l| l != file.analysis_language()) {
            return Ok(Vec::new());
        }
        match self.rule.select {
            SubjectKind::File if ctx.applies.admits_file(file) => {
                let value = self.file_value(file, text);
                self.shared.request().set_file(value.clone_as_boxed());
                let anchor = Anchor {
                    file: file.path.clone(),
                    span: top_of_file(),
                    symbol: None,
                };
                Ok(self
                    .judge(
                        value,
                        anchor,
                        &file.path.to_string_lossy(),
                        self.module_of_file(file).as_deref(),
                    )?
                    .into_iter()
                    .collect())
            }
            SubjectKind::Symbol
            | SubjectKind::Function
            | SubjectKind::Test
            | SubjectKind::Event => self.check_symbols(ctx, file),
            SubjectKind::Reference => self.check_references(ctx, file),
            SubjectKind::Comment => self.check_comments(ctx, file),
            SubjectKind::Directive => self.check_directives(file),
            SubjectKind::File | SubjectKind::Module | SubjectKind::Project | SubjectKind::Rule => {
                Ok(Vec::new())
            }
        }
    }

    /// The file as the expressions see it, with the attributes they read.
    fn file_value(&self, file: &File, text: &Text) -> Var {
        let mut value = self.builder.file(file, text);
        attribute::inject_file(&mut value, &self.attributes);
        cel_var(&value)
    }

    /// Tells the run what the check did not apply to, once: the subjects of a
    /// language that has not an attribute the check reads.
    pub(super) fn tell_skipped(&self, ctx: &Context) {
        let language = self.shared.request().language();
        for field in self.skipped.take() {
            ctx.notices.push(format!(
                "{}: not applicable to {language} subjects, which have no `{field}`",
                self.meta.id
            ));
        }
    }

    /// The symbols of `file` that are subjects of the rule's scope.
    fn check_symbols(&self, ctx: &Context, file: &File) -> Result<Vec<Diagnostic>, PluginError> {
        let project = ctx.model;
        let select = self.rule.select;
        let natives = select
            .is_symbol()
            .then(|| self.natives(select.name(), &file.path))
            .transpose()?;
        let mut found = Vec::new();
        for symbol in project
            .symbols_in(&file.path)
            .filter(|s| ctx.applies.admits_symbol(project, s))
            .filter(|s| {
                self.focus
                    .is_none_or(|language| project.language_of(s) == Some(language))
            })
        {
            let Some(natives) = &natives else {
                found.extend(self.judge_events(symbol)?);
                continue;
            };
            let place = natives.position(symbol.id.as_str());
            if let Some(at) = place
                && let Some(subject) =
                    attribute::subject(natives, at, &self.attributes, symbol.id.as_str())
            {
                found.extend(self.judge_symbol(symbol, subject)?);
            }
        }
        Ok(found)
    }

    /// The attributes of the subjects of the kind `kind` in `file` as the graph
    /// holds them.
    fn natives(&self, kind: &str, file: &Path) -> Result<Arc<Natives>, PluginError> {
        let class = class_for(kind, &self.rule.class);
        self.queries
            .pull(NATIVE, &attribute_key(kind, class, &file.to_string_lossy()))?
            .downcast::<Natives>()
            .map_err(|_| PluginError::Failed(format!("`{NATIVE}` has an unexpected value")))
    }

    /// One finding per event of the function, at the event.
    fn judge_events(&self, function: &Symbol) -> Result<Vec<Diagnostic>, PluginError> {
        let mut found = Vec::new();
        for event in self.builder.event_fields(function) {
            let place = Anchor {
                file: function.file.clone(),
                span: event.span,
                symbol: Some(function.id.clone()),
            };
            found.extend(self.judge(
                event.native,
                place,
                &event.key,
                Some(function.id.module()),
            )?);
        }
        Ok(found)
    }

    /// The comments of `file` that are subjects of the rule's scope.
    fn check_comments(&self, ctx: &Context, file: &File) -> Result<Vec<Diagnostic>, PluginError> {
        let project = ctx.model;
        let natives = self.natives(SubjectKind::Comment.name(), &file.path)?;
        let mut found = Vec::new();
        for (at, comment) in project.comments_in(&file.path).enumerate() {
            if !ctx.applies.admits_comment(project.file(&comment.file)) {
                continue;
            }
            let Some(value) = held(&natives, at) else {
                return Err(PluginError::Failed(format!(
                    "{}: a comment has no attributes",
                    file.path.display()
                )));
            };
            let place = Anchor {
                file: file.path.clone(),
                span: comment.span,
                symbol: None,
            };
            found.extend(self.judge(
                value,
                place,
                &comment.text,
                self.module_of_file(file).as_deref(),
            )?);
        }
        Ok(found)
    }

    /// The references that stand in `file` and are subjects of the rule's
    /// scope.
    fn check_references(&self, ctx: &Context, file: &File) -> Result<Vec<Diagnostic>, PluginError> {
        let project = ctx.model;
        let references: Vec<&Reference> = project
            .references_in(&file.path)
            .filter(|r| {
                self.rule
                    .kind
                    .as_deref()
                    .is_none_or(|kind| r.kind.as_str() == kind)
            })
            .collect();
        let ids = base::reference_ids(&file.path, references.iter().copied());
        let mut found = Vec::new();
        for (reference, id) in references.into_iter().zip(&ids) {
            let Some(place) = reference_anchor(ctx, file, reference) else {
                continue;
            };
            let value = cel_var(&self.builder.reference(reference, &file.path, id));
            found.extend(self.judge_at(value, || Some(place), id, None)?);
        }
        Ok(found)
    }

    /// The directives of `file`, one subject per rule each names, as the
    /// engine judged them.
    fn check_directives(&self, file: &File) -> Result<Vec<Diagnostic>, PluginError> {
        let Some(directives) = self.builder.directives(&file.path) else {
            return Err(PluginError::Failed(format!(
                "{}: the directives are judged after the other rules, and this rule ran before",
                self.meta.id
            )));
        };
        let mut found = Vec::new();
        for directive in directives {
            let span = serde_json::from_value(directive["place"].clone()).map_err(|e| {
                PluginError::Failed(format!("{}: a directive has no place: {e}", self.meta.id))
            })?;
            let place = Anchor {
                file: file.path.clone(),
                span,
                symbol: None,
            };
            let key = directive["snippet"].as_str().unwrap_or_default().to_owned();
            found.extend(self.judge(
                cel_var(&directive),
                place,
                &key,
                self.module_of_file(file).as_deref(),
            )?);
        }
        Ok(found)
    }

    pub(super) fn check_project(&self, ctx: &Context) -> Result<Vec<Diagnostic>, PluginError> {
        let project = ctx.model;
        // Where the modules are is read when a finding needs it: a rule
        // about modules that finds none does not depend on it.
        let declared = LazyCell::new(|| modules::index(project));
        let mut found = Vec::new();
        match self.rule.select {
            SubjectKind::Module => {
                for module in project.modules() {
                    let Some(declared) = declared.get(module.path.as_str()) else {
                        continue;
                    };
                    if !admits_module(ctx, declared, module) {
                        continue;
                    }
                    let value = cel_var(&self.builder.module(module, declared));
                    let place = Anchor {
                        file: declared.anchor.file.clone(),
                        span: top_of_file(),
                        symbol: None,
                    };
                    found.extend(self.judge(value, place, &module.path, Some(&module.path))?);
                }
            }
            SubjectKind::Rule => found.extend(self.check_rules(ctx.documents)?),
            _ => {}
        }
        Ok(found)
    }

    /// The rule documents of the project that are subjects.
    fn check_rules(&self, documents: &Documents) -> Result<Vec<Diagnostic>, PluginError> {
        let mut found = Vec::new();
        for document in documents.list().iter().filter(|d| d.kind == "Rule") {
            let value = cel_var(&base::document(document, documents.attributes_of(document)));
            let place = Anchor {
                file: document.file.clone(),
                span: Span {
                    start: document.at,
                    end: document.at,
                },
                symbol: None,
            };
            // A rule is the same one under another name.
            let key = document.uid.as_deref().unwrap_or(&document.name);
            found.extend(self.judge(value, place, key, None)?);
        }
        Ok(found)
    }

    fn judge_symbol(
        &self,
        symbol: &Symbol,
        value: Selected,
    ) -> Result<Option<Diagnostic>, PluginError> {
        let place = Anchor {
            file: symbol.file.clone(),
            span: crate::base::span_of(self.builder.project(), &symbol.id),
            symbol: Some(symbol.id.clone()),
        };
        self.judge(value, place, symbol.id.as_str(), Some(symbol.id.module()))
    }

    /// Evaluates the rule for one selected value; a finding is reported at
    /// `place` unless the check says otherwise. A variable of the file that
    /// could not be found is the failure, not the expression that read it.
    fn judge(
        &self,
        value: impl Into<Selected>,
        place: Anchor,
        key: &str,
        module: Option<&str>,
    ) -> Result<Option<Diagnostic>, PluginError> {
        self.judge_at(value, || Some(place), key, module)
    }

    /// The module of the first symbol of `file` by position, when a check
    /// reads `request.module`: the module the file's subjects are in.
    fn module_of_file(&self, file: &File) -> Option<String> {
        if !self.rule.variables.needs.request_module() {
            return None;
        }
        crate::base::file_module(self.builder.project(), file)
    }

    /// [`Evaluation::judge`] for a subject whose place is found only when the
    /// subject is, and that is no subject of the rule where it has none.
    fn judge_at(
        &self,
        value: impl Into<Selected>,
        place: impl FnOnce() -> Option<Anchor>,
        key: &str,
        module: Option<&str>,
    ) -> Result<Option<Diagnostic>, PluginError> {
        let value = value.into();
        let judged = NodeScope::new(&self.shared, Some(value.val()))
            .in_module(self.builder.request_module(&self.shared, module));
        self.judge_in(&judged, place, key).map_err(|error| {
            judged.failure().map_or(error, |message| {
                PluginError::Incomplete(format!("{}: execution error: {message}", self.meta.id))
            })
        })
    }

    /// [`Evaluation::judge_at`] in the variables of the subject judged. A
    /// subject whose language has not an attribute that the check reads is
    /// not applicable: no finding, and no failure.
    fn judge_in(
        &self,
        judged: &NodeScope<'_>,
        place: impl FnOnce() -> Option<Anchor>,
        key: &str,
    ) -> Result<Option<Diagnostic>, PluginError> {
        let language = self.shared.request().language();
        let mut frame = Frame::new(&self.meta.id, &self.rule.variables.library)
            .absent_in(&self.rule.variables.absent, language);
        frame.share(judged);
        match self.judge_frame(&frame, place, key) {
            Err(_) if let Some(field) = frame.unavailable() => {
                self.skipped.borrow_mut().insert(field);
                Ok(None)
            }
            judged => judged,
        }
    }

    fn judge_frame(
        &self,
        frame: &Frame,
        place: impl FnOnce() -> Option<Anchor>,
        key: &str,
    ) -> Result<Option<Diagnostic>, PluginError> {
        let rule = self.rule;
        let found = frame.truth(&rule.condition)?;
        let abstain = rule.abstain.as_ref().filter(|_| self.reviewing);
        match (abstain, found) {
            (None, false) => return Ok(None),
            (Some(abstain), false) if !abstain.asks(frame)? => return Ok(None),
            _ => {}
        }
        let Some(place) = place() else {
            return Ok(None);
        };
        // The message and evidence of a subject only suspected may read what
        // the subject does not have: they are then left empty.
        let message = frame.text(&rule.message);
        let evidence = frame.evidence(&rule.evidence);
        let (message, evidence) = if found {
            (message?, evidence?)
        } else {
            (message.unwrap_or_default(), evidence.unwrap_or_default())
        };
        // Like the message, the place of a subject only suspected may name what
        // the subject does not have: it is then the default.
        let selected = place.file.to_string_lossy().into_owned();
        let place = match self.place(frame, place.clone()) {
            Err(error) if found => return Err(error),
            placed => placed.unwrap_or(place),
        };
        let (subject, fingerprint) = match &rule.identity {
            Some(identity) => {
                let subject = frame.string(&identity.subject, "identity.subject")?;
                let snippet = match &identity.snippet {
                    Some(program) => frame.string(program, "identity.snippet")?,
                    None => String::new(),
                };
                let fingerprint = self.meta.fingerprint(&subject, &snippet);
                (subject, fingerprint)
            }
            None => (
                subject_key(&selected, key),
                self.meta.fingerprint(&place.file.to_string_lossy(), key),
            ),
        };
        let mut diagnostic = Diagnostic::new(
            &self.meta.id,
            self.meta.severity,
            message,
            place.file,
            place.span,
            fingerprint,
        );
        diagnostic.symbol = place.symbol.map(|id| id.as_str().to_owned());
        diagnostic.subject = Some(subject);
        diagnostic.evidence = evidence;
        if let Some(abstain) = abstain {
            let native = abstain.attribute_of(frame)?;
            self.candidates.borrow_mut().push(Candidate {
                diagnostic: diagnostic.clone(),
                native,
                decided: found,
            });
            if !found {
                return Ok(None);
            }
        }
        Ok(Some(diagnostic))
    }

    fn place(&self, frame: &Frame, default: Anchor) -> Result<Anchor, PluginError> {
        let Some(at) = &self.rule.at else {
            return Ok(default);
        };
        if let Some(program) = &at.symbol {
            let text = frame.string(program, "at.symbol")?;
            let symbol = SymbolId::parse(&text)
                .and_then(|id| self.builder.project().symbol(&id))
                .ok_or_else(|| {
                    frame.fail(format!(
                        "`at.symbol` is `{text}`, not a symbol of the project"
                    ))
                })?;
            return Ok(Anchor {
                file: symbol.file.clone(),
                span: crate::base::span_of(self.builder.project(), &symbol.id),
                symbol: Some(symbol.id.clone()),
            });
        }
        let line = |program: &Option<Arc<SharedProgram>>,
                    what: &str|
         -> Result<Option<u32>, PluginError> {
            program
                .as_ref()
                .map(|p| Ok(u32::try_from(frame.int(p, what)?.max(1)).unwrap_or(u32::MAX)))
                .transpose()
        };
        let start = line(&at.line, "at.line")?;
        let end = line(&at.end_line, "at.endLine")?;
        let position = |line: u32| Position { line, col: 1 };
        let span = match (start, end) {
            (None, None) => default.span,
            (Some(s), None) => Span {
                start: position(s),
                end: position(s),
            },
            (None, Some(e)) => Span {
                start: default.span.start,
                end: position(e),
            },
            (Some(s), Some(e)) => Span {
                start: position(s),
                end: position(e),
            },
        };
        Ok(Anchor { span, ..default })
    }
}

/// The subject at `place` of `attributes`, if it has an attribute.
fn held(natives: &Arc<Natives>, place: usize) -> Option<Selected> {
    natives.at(place)?.val()?;
    Some(Selected::Held(Arc::clone(natives), place))
}
