//! The settings of a group over their layers (MOD-6).

use std::collections::BTreeMap;
use std::error::Error;

use eventfull_module_api::{MODEL_MAX, SettingsGroupOwned};
use eventfull_module_host::{GroupModel, GroupTexts, Layer, LayerError, LayerText, Merged, ModelError, Source};
use eventfull_module_trial::group;
use eventfull_module_trial_api::bundle::SOURCE_BUNDLE;
use eventfull_module_trial_api::{Ending, TrialSettingsOwned};
use proptest::prelude::*;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned, UNib32};
use toml_edit::{DocumentMut, Table};
#[cfg(target_os = "linux")]
use ww_self::Length;
use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, TypeLocationOwned, TypeOwned, ValueOwned};

/// The trial module's group.
fn trial() -> GroupModel {
    GroupModel::read(&group()).expect("the trial group has a good model")
}

/// A settings file, or the group's table in one.
fn toml(text: &str) -> DocumentMut {
    text.parse().expect("the test's TOML is right")
}

fn json_layer(source: Source, text: &str) -> Layer<'_> {
    Layer { source, text: LayerText::Json(text) }
}

fn toml_layer(source: Source, table: &Table) -> Layer<'_> {
    Layer { source, text: LayerText::Toml(table) }
}

/// The group's settings as the module reads them.
fn settings(merged: &Merged) -> TrialSettingsOwned {
    TrialSettingsOwned::from_ww_bytes_owned(&merged.bytes).expect("the module reads its settings")
}

/// `settings` as a value of the model.
fn value(model: &GroupModel, settings: &TrialSettingsOwned) -> ValueOwned {
    let bytes = settings.to_ww_bytes_owned().expect("settings are written");
    ValueOwned::des_shrink_wrap_dyn(&bytes, model.ty(), model.bundle()).expect("settings are of the group")
}

fn from(entries: &[(&str, Source)]) -> BTreeMap<String, Source> {
    entries.iter().map(|(path, source)| ((*path).to_owned(), *source)).collect()
}

/// The dropped fields with their layers.
fn dropped(merged: &Merged) -> Vec<(Source, &str)> {
    merged.dropped.iter().map(|dropped| (dropped.source, dropped.field.as_str())).collect()
}

/// A group with a struct in it, `limits`, and an optional one, `extra`: made of the fields of the trial settings.
fn nested_group() -> SettingsGroupOwned {
    let mut bundle = ApiBundleOwned::from_ww_bytes_owned(SOURCE_BUNDLE).expect("the crate has its bundle");
    let (crate_idx, settings) = bundle
        .types
        .iter()
        .find_map(|location| match location {
            TypeLocationOwned::InLine { ty: TypeOwned::Struct(item), crate_idx } if item.ident == "TrialSettings" => {
                Some((*crate_idx, item.clone()))
            }
            _ => None,
        })
        .expect("the bundle has the settings");
    let FieldsOwned::Named(fields) = &settings.fields else {
        panic!("the settings have named fields")
    };
    let field = |name: &str| {
        fields
            .iter()
            .find(|field| field.ident.as_deref() == Some(name))
            .expect("a field of the trial")
            .clone()
    };
    let renamed = |name: &str, ty: TypeOwned| FieldOwned { ident: Some(name.to_owned()), ty, ..field("header") };

    let mut limits = settings.clone();
    limits.ident = "Limits".into();
    limits.fields = FieldsOwned::Named(vec![field("header"), field("digits")]);
    let at = UNib32(u32::try_from(bundle.types.len()).expect("a bundle has few types"));
    let limits_ty = TypeOwned::OutOfLine { type_idx: at };
    bundle.types.push(TypeLocationOwned::InLine { ty: TypeOwned::Struct(limits), crate_idx });

    let mut nested = settings.clone();
    nested.ident = "Nested".into();
    nested.fields = FieldsOwned::Named(vec![
        field("separator"),
        renamed("limits", limits_ty.clone()),
        renamed("extra", TypeOwned::Option { some_ty: Box::new(limits_ty) }),
    ]);
    let nested_ty = TypeOwned::Struct(nested);
    bundle.types.push(TypeLocationOwned::InLine { ty: nested_ty.clone(), crate_idx });
    bundle.root.trait_name = "Nested".into();
    bundle.root.items.clear();

    let named = |fields: Vec<(&str, ValueOwned)>| ValueOwned::Struct {
        fields: FieldsValueOwned::Named(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()),
    };
    let initial = named(vec![
        ("separator", ValueOwned::String(",".into())),
        ("limits", named(vec![("header", ValueOwned::Bool(true)), ("digits", ValueOwned::Option(None))])),
        ("extra", ValueOwned::Option(None)),
    ]);
    SettingsGroupOwned {
        id: "tech.vhrd.nested".into(),
        label: "Nested".into(),
        initial: initial.ser_shrink_wrap_dyn(&nested_ty, &bundle).expect("the defaults are of the struct"),
        model: bundle.to_ww_bytes_owned().expect("a bundle is written"),
    }
}

fn nested() -> GroupModel {
    GroupModel::read(&nested_group()).expect("the nested group has a good model")
}

/// The value a JSON layer gives over the defaults, nothing dropped.
fn over_defaults(model: &GroupModel, text: &str) -> ValueOwned {
    let merged = model.merge(&[json_layer(Source::Project, text)]).expect("the layer is an object");
    assert_eq!(merged.dropped, []);
    merged.value
}

#[test]
fn no_layer_gives_the_defaults() {
    let model = trial();
    let merged = model.merge(&[]).expect("nothing to go wrong");
    assert_eq!(merged.bytes, group().initial);
    assert_eq!(&merged.value, model.defaults());
    assert_eq!(merged.from, BTreeMap::new());
    assert_eq!(merged.dropped, []);
}

#[test]
fn the_strongest_layer_gives_each_field_and_is_named() {
    let program = toml("separator = \";\"\nheader = false\nending = \"cr_lf\"\n");
    let merged = trial()
        .merge(&[
            toml_layer(Source::Program, &program),
            json_layer(Source::Project, r#"{"separator": "|", "digits": 3}"#),
            json_layer(Source::Use, r#"{"digits": 5}"#),
        ])
        .expect("three good layers");
    let expected = TrialSettingsOwned {
        separator: "|".into(),
        digits: Some(5),
        header: false,
        ending: Ending::CrLf,
    };
    assert_eq!(settings(&merged), expected);
    let sources = [
        ("separator", Source::Project),
        ("digits", Source::Use),
        ("header", Source::Program),
        ("ending", Source::Program),
    ];
    assert_eq!(merged.from, from(&sources));
    assert_eq!(merged.dropped, []);
}

#[test]
fn layers_out_of_order_or_twice_are_refused() {
    let model = trial();
    let project = json_layer(Source::Project, "{}");
    let refused = model.merge(&[json_layer(Source::Use, "{}"), project]);
    assert_eq!(refused, Err(LayerError::Order { source: Source::Project }));
    assert_eq!(model.merge(&[project, project]), Err(LayerError::Order { source: Source::Project }));
}

#[test]
fn a_wrong_field_is_dropped_by_name_and_the_others_count() {
    let program = toml("rows = 5\nheader = \"maybe\"\nseparator = \";\"\n");
    let merged = trial()
        .merge(&[
            toml_layer(Source::Program, &program),
            json_layer(Source::Project, r#"{"digits": 300, "ending": "Cr", "header": false}"#),
        ])
        .expect("wrong fields are no error");
    assert_eq!(
        settings(&merged),
        TrialSettingsOwned {
            separator: ";".into(),
            digits: None,
            header: false,
            ending: Ending::Lf
        }
    );
    let mut names = dropped(&merged);
    names.sort_unstable();
    let expected = [
        (Source::Program, "header"),
        (Source::Program, "rows"),
        (Source::Project, "digits"),
        (Source::Project, "ending"),
    ];
    assert_eq!(names, expected);
    assert!(merged.dropped.iter().all(|dropped| !dropped.why.is_empty()));
    assert_eq!(merged.from, from(&[("separator", Source::Program), ("header", Source::Project)]));
}

#[test]
fn a_dropped_name_can_not_steer_the_terminal() {
    let merged = trial().merge(&[json_layer(Source::Project, r#"{"\u001b[2J\u202e": 1}"#)]).expect("an object");
    let names: Vec<_> = merged.dropped.iter().map(|dropped| dropped.field.as_str()).collect();
    assert_eq!(names, [" [2J "]);
}

#[test]
fn null_unsets_an_optional_field_only() {
    let merged = trial()
        .merge(&[
            json_layer(Source::Project, r#"{"digits": 3}"#),
            json_layer(Source::Use, r#"{"digits": null, "header": null}"#),
        ])
        .expect("two objects");
    assert_eq!(settings(&merged).digits, None);
    assert!(settings(&merged).header);
    assert_eq!(merged.from, from(&[("digits", Source::Use)]));
    assert_eq!(dropped(&merged), [(Source::Use, "header")]);
}

#[test]
fn a_toml_marker_unsets_an_optional_field_only() {
    let base = toml("digits = 3\n");
    let above = toml("digits = { unset_to_none = true }\nheader = { unset_to_none = true }\nseparator = { use_parent = true }\n");
    let merged = trial()
        .merge(&[toml_layer(Source::Program, &base), toml_layer(Source::Project, &above)])
        .expect("two tables");
    assert_eq!(settings(&merged).digits, None);
    assert_eq!(merged.from, from(&[("digits", Source::Project)]));
    assert_eq!(dropped(&merged), [(Source::Project, "header")]);
}

#[test]
fn nested_fields_merge_key_by_key() {
    let model = nested();
    let program = toml("[limits]\nheader = false\ndigits = 1\n");
    let merged = model
        .merge(&[
            toml_layer(Source::Program, &program),
            json_layer(Source::Use, r#"{"limits": {"digits": 2, "rows": 1}}"#),
        ])
        .expect("two good layers");
    assert_eq!(merged.value, over_defaults(&model, r#"{"limits": {"header": false, "digits": 2}}"#));
    assert_eq!(merged.from, from(&[("limits.header", Source::Program), ("limits.digits", Source::Use)]));
    assert_eq!(dropped(&merged), [(Source::Use, "limits.rows")]);
}

#[test]
fn an_optional_struct_is_set_whole_then_key_by_key_then_unset() {
    let model = nested();
    let project = json_layer(Source::Project, r#"{"extra": {"header": true, "digits": 1}}"#);
    let digits = json_layer(Source::Use, r#"{"extra": {"digits": 2}}"#);
    let merged = model.merge(&[project, digits]).expect("two good layers");
    assert_eq!(merged.value, over_defaults(&model, r#"{"extra": {"header": true, "digits": 2}}"#));
    let sources = [
        ("extra", Source::Project),
        ("extra.header", Source::Project),
        ("extra.digits", Source::Use),
    ];
    assert_eq!(merged.from, from(&sources));

    let merged = model.merge(&[project, json_layer(Source::Use, r#"{"extra": null}"#)]).expect("two good layers");
    assert_eq!(&merged.value, model.defaults());
    assert_eq!(merged.from, from(&[("extra", Source::Use)]), "nothing is left of what was below it");
}

#[test]
fn a_layer_that_is_no_object_is_refused() {
    for text in ["", "[]", "5", "{", r#"{"digits": 1} x"#] {
        let refused = trial().merge(&[json_layer(Source::Project, text)]);
        assert!(matches!(refused, Err(LayerError::NotFields { source: Source::Project, .. })), "{text}: {refused:?}");
    }
}

#[test]
fn a_layer_past_the_limits_is_refused() {
    let model = trial();
    let long = "x".repeat(256 << 10);
    let json = format!(r#"{{"separator": "{long}"}}"#);
    assert_eq!(model.merge(&[json_layer(Source::Use, &json)]), Err(LayerError::TooLong { source: Source::Use }));
    let table = toml(&format!("separator = \"{long}\"\n"));
    assert_eq!(
        model.merge(&[toml_layer(Source::Program, &table)]),
        Err(LayerError::TooLong { source: Source::Program })
    );

    let lists = |count: usize| format!("{}{}", "[".repeat(count), "]".repeat(count));
    let json = format!(r#"{{"x": {}}}"#, lists(31));
    assert_eq!(
        dropped(&model.merge(&[json_layer(Source::Use, &json)]).expect("32 levels are taken")),
        [(Source::Use, "x")]
    );
    let json = format!(r#"{{"x": {}}}"#, lists(32));
    assert_eq!(model.merge(&[json_layer(Source::Use, &json)]), Err(LayerError::TooDeep { source: Source::Use }));
    // far past what a parser that calls itself could take
    let json = format!(r#"{{"x": {}}}"#, lists(100_000));
    assert_eq!(model.merge(&[json_layer(Source::Use, &json)]), Err(LayerError::TooDeep { source: Source::Use }));

    let table = toml(&format!("x = {}\n", lists(31)));
    assert_eq!(
        dropped(&model.merge(&[toml_layer(Source::Program, &table)]).expect("32 levels are taken")),
        [(Source::Program, "x")]
    );
    let table = toml(&format!("x = {}\n", lists(32)));
    assert_eq!(
        model.merge(&[toml_layer(Source::Program, &table)]),
        Err(LayerError::TooDeep { source: Source::Program })
    );
}

#[test]
fn brackets_in_a_string_are_no_levels() {
    let brackets = format!(r#"\"{}"#, "[".repeat(40));
    let merged = trial()
        .merge(&[json_layer(Source::Use, &format!(r#"{{"separator": "{brackets}"}}"#))])
        .expect("one level");
    assert_eq!(settings(&merged).separator, format!("\"{}", "[".repeat(40)));
}

#[test]
fn write_toml_keeps_comments_and_unchanged_fields() {
    let model = trial();
    let mut file = toml("# how it looks\nseparator   =  ';' # a semicolon\n\n# lines\nheader = false # none\n");
    let mut wanted = settings(&model.merge(&[toml_layer(Source::Program, &file)]).expect("a good file"));
    wanted.header = true;
    wanted.digits = Some(2);
    model
        .write_toml(&mut file, model.defaults(), &value(&model, &wanted))
        .expect("the value is of the group");
    let text = file.to_string();
    assert!(
        text.starts_with("# how it looks\nseparator   =  ';' # a semicolon\n\n# lines\nheader = true # none\n"),
        "{text}"
    );
    assert_eq!(settings(&model.merge(&[toml_layer(Source::Program, &file)]).expect("what was written")), wanted);
    assert!(!text.contains("ending"), "a field like the one below is not added: {text}");
}

#[test]
fn a_field_the_module_does_not_have_goes_when_the_group_is_written() {
    let model = nested();
    let mut file = toml("rows = 5\nseparator = \";\"\n\n[limits]\ncolumns = 2\nheader = false\n");
    let before = file.to_string();
    let merged = model.merge(&[toml_layer(Source::Program, &file)]).expect("a good file");
    let mut names = dropped(&merged);
    names.sort_unstable();
    assert_eq!(names, [(Source::Program, "limits.columns"), (Source::Program, "rows")]);
    assert_eq!(file.to_string(), before, "it stays until the person changes the group");

    model.write_toml(&mut file, model.defaults(), &merged.value).expect("the value is of the group");
    assert_eq!(file.to_string(), "separator = \";\"\n\n[limits]\nheader = false\n");
}

#[test]
fn write_toml_unsets_what_is_set_below() {
    let model = trial();
    let below = over_defaults(&model, r#"{"digits": 3}"#);
    let mut file = DocumentMut::new();
    model.write_toml(&mut file, &below, model.defaults()).expect("the value is of the group");
    assert_eq!(file.to_string(), "digits = { unset_to_none = true }\n");
}

#[test]
fn a_value_of_another_group_is_not_written() {
    let model = trial();
    let other = nested();
    let mut file = toml("separator = \";\" # mine\n");
    let refused = model.write_toml(&mut file, model.defaults(), other.defaults());
    assert!(matches!(refused, Err(LayerError::Encode(_))), "{refused:?}");
    assert_eq!(file.to_string(), "separator = \";\" # mine\n");
    let refused = model.write_json(model.defaults(), other.defaults());
    assert!(matches!(refused, Err(LayerError::Encode(_))), "{refused:?}");
}

#[test]
fn write_json_has_only_what_differs_in_the_order_of_the_module() {
    let model = trial();
    let wanted = TrialSettingsOwned {
        separator: ",".into(),
        digits: Some(3),
        header: true,
        ending: Ending::CrLf,
    };
    let text = model.write_json(model.defaults(), &value(&model, &wanted)).expect("the value is of the group");
    assert_eq!(text.as_deref(), Some(r#"{"digits":3,"ending":"CrLf"}"#));
    assert_eq!(model.write_json(model.defaults(), model.defaults()), Ok(None));
    let back = model.write_json(&value(&model, &wanted), model.defaults()).expect("the value is of the group");
    assert_eq!(back.as_deref(), Some(r#"{"digits":null,"ending":"Lf"}"#));
}

#[test]
fn write_json_goes_into_nested_fields() {
    let model = nested();
    let wanted = over_defaults(&model, r#"{"limits": {"digits": 4}}"#);
    let text = model.write_json(model.defaults(), &wanted).expect("the value is of the group");
    assert_eq!(text.as_deref(), Some(r#"{"limits":{"digits":4}}"#));
}

proptest! {
    /// Whatever the settings below and above, what is written over the one gives the other.
    #[test]
    fn what_is_written_merges_back(
        below in (".*", any::<Option<u8>>(), any::<bool>(), any::<bool>()),
        above in (".*", any::<Option<u8>>(), any::<bool>(), any::<bool>()),
    ) {
        let model = trial();
        let random = |(separator, digits, header, is_long): (String, Option<u8>, bool, bool)| {
            value(&model, &TrialSettingsOwned { separator, digits, header, ending: if is_long { Ending::CrLf } else { Ending::Lf } })
        };
        let (below, above) = (random(below), random(above));
        let base = model.write_json(model.defaults(), &below).expect("of the group").unwrap_or_else(|| "{}".into());

        let text = model.write_json(&below, &above).expect("of the group");
        prop_assert_eq!(text.is_none(), below == above);
        let text = text.unwrap_or_else(|| "{}".into());
        let merged = model.merge(&[json_layer(Source::Project, &base), json_layer(Source::Use, &text)]).expect("two objects");
        prop_assert_eq!(&merged.value, &above);
        prop_assert!(merged.dropped.is_empty());

        let mut file = DocumentMut::new();
        model.write_toml(&mut file, model.defaults(), &above).expect("of the group");
        let read = toml(&file.to_string());
        let merged = model.merge(&[toml_layer(Source::Program, &read)]).expect("a table");
        prop_assert_eq!(&merged.value, &above);
    }

    /// Bytes nobody vouches for are an error or a model, never a panic.
    #[test]
    fn a_model_of_random_bytes_does_no_harm(model in prop::collection::vec(any::<u8>(), 0..512)) {
        let group = SettingsGroupOwned { model, ..group() };
        prop_assert!(GroupModel::read(&group).is_err());
    }

    /// A model with bytes changed gives an error or a model that merges.
    #[test]
    fn a_model_with_changed_bytes_does_no_harm(changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4)) {
        let mut changed = group();
        for (at, byte) in changes {
            let at = at.index(changed.model.len());
            if let Some(slot) = changed.model.get_mut(at) {
                *slot = byte;
            }
        }
        if let Ok(model) = GroupModel::read(&changed) {
            let merged = model.merge(&[json_layer(Source::Use, r#"{"separator": ";", "digits": 1}"#)]);
            prop_assert!(merged.is_ok(), "{:?}", merged);
        }
    }

    /// Any text is an error or groups that write the same text.
    #[test]
    fn groups_of_any_text_give_it_back(text in r#"[{}\[\]":, a1\\\n]{0,40}"#) {
        if let Ok(groups) = GroupTexts::parse(&text)
            && !text.trim().is_empty()
        {
            prop_assert_eq!(groups.to_text(), text);
        }
    }
}

#[test]
fn a_model_with_items_describes_no_struct() {
    let group = SettingsGroupOwned { model: SOURCE_BUNDLE.to_vec(), ..group() };
    let refused = GroupModel::read(&group).expect_err("the whole contract is no settings group");
    assert!(matches!(refused, ModelError::NoType), "{refused:?}");
}

#[test]
fn a_model_too_long_is_not_read() {
    let refused = GroupModel::read(&SettingsGroupOwned { model: vec![0; MODEL_MAX + 1], ..group() }).expect_err("too long");
    assert!(matches!(refused, ModelError::TooLong), "{refused:?}");
}

#[test]
fn defaults_of_another_type_are_refused_with_their_cause() {
    // read from the back, the length of the separator never ends
    let refused = GroupModel::read(&SettingsGroupOwned { initial: vec![0xff; 3], ..group() }).expect_err("no settings");
    assert!(matches!(refused, ModelError::Defaults(_)), "{refused:?}");
    assert!(refused.source().is_some());
}

/// [nested_group] with its types changed.
fn changed_types(change: impl FnOnce(&mut ApiBundleOwned)) -> ModelError {
    let mut group = nested_group();
    let mut bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).expect("the nested model is a bundle");
    change(&mut bundle);
    group.model = bundle.to_ww_bytes_owned().expect("a bundle is written");
    GroupModel::read(&group).expect_err("the model is wrong")
}

/// The fields of the last struct of `bundle`, the group's own.
fn last_fields(bundle: &mut ApiBundleOwned) -> &mut Vec<FieldOwned> {
    match bundle.types.last_mut() {
        Some(TypeLocationOwned::InLine { ty: TypeOwned::Struct(item), .. }) => match &mut item.fields {
            FieldsOwned::Named(fields) => fields,
            other => panic!("no named fields: {other:?}"),
        },
        other => panic!("no struct: {other:?}"),
    }
}

#[test]
fn a_model_that_refers_to_no_type_is_refused() {
    let refused = changed_types(|bundle| {
        for field in last_fields(bundle) {
            field.ty = TypeOwned::OutOfLine { type_idx: UNib32(9999) };
        }
    });
    assert!(matches!(refused, ModelError::Types(_)), "{refused:?}");
}

#[test]
fn a_field_name_that_makes_paths_ambiguous_is_refused() {
    for name in ["", "limits.header", "unset_to_none", "use_parent", "separator", "a\u{1b}b"] {
        let refused = changed_types(|bundle| {
            if let Some(field) = last_fields(bundle).last_mut() {
                field.ident = Some(name.to_owned());
            }
        });
        assert!(matches!(refused, ModelError::FieldName(_)), "{name:?}: {refused:?}");
    }
}

/// The type `u8`, as the field `digits` is an option of it.
#[cfg(target_os = "linux")]
fn group_byte(bundle: &ApiBundleOwned) -> Box<TypeOwned> {
    let structs = bundle.types.iter().filter_map(|location| match location {
        TypeLocationOwned::InLine { ty: TypeOwned::Struct(item), .. } => Some(&item.fields),
        _ => None,
    });
    let mut fields = structs
        .filter_map(|fields| {
            if let FieldsOwned::Named(fields) = fields {
                Some(fields)
            } else {
                None
            }
        })
        .flatten();
    let digits = fields.find_map(|field| match &field.ty {
        TypeOwned::Option { some_ty } if field.ident.as_deref() == Some("digits") => Some(some_ty.clone()),
        _ => None,
    });
    digits.expect("the trial has the field")
}

/// [nested_group] with a list, `rows`, of structs whose one field is an array of `pad_bytes` that has a default.
#[cfg(target_os = "linux")]
fn padded_group(pad_bytes: u32) -> SettingsGroupOwned {
    let mut group = nested_group();
    let mut bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).expect("the nested model is a bundle");
    let at = UNib32(u32::try_from(bundle.types.len()).expect("a bundle has few types"));
    let Some(TypeLocationOwned::InLine { ty: TypeOwned::Struct(nested), crate_idx }) = bundle.types.last().cloned() else {
        panic!("the group's struct is the last type")
    };
    let flag = last_fields(&mut bundle).first().expect("the group has fields").clone();
    let byte = group_byte(&bundle);
    let pad = FieldOwned {
        ident: Some("pad".into()),
        default: Some(ValueOwned::Bool(false)),
        ty: TypeOwned::Array { len: Length::Fixed(UNib32(pad_bytes)), ty: byte },
        ..flag.clone()
    };
    let rows = TypeOwned::Vec(Box::new(TypeOwned::OutOfLine { type_idx: at }));
    last_fields(&mut bundle).push(FieldOwned { ident: Some("rows".into()), ty: rows, ..flag });
    let Some(TypeLocationOwned::InLine { ty: group_ty, .. }) = bundle.types.last().cloned() else {
        panic!("the group's struct is still the last type")
    };
    let mut row = nested;
    row.ident = "Row".into();
    row.fields = FieldsOwned::Named(vec![pad]);
    bundle.types.push(TypeLocationOwned::InLine { ty: TypeOwned::Struct(row), crate_idx });

    let mut initial = self::nested().defaults().clone();
    let ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) } = &mut initial else {
        panic!("the defaults are a struct")
    };
    fields.push(("rows".into(), ValueOwned::Vec(vec![])));
    group.initial = initial.ser_shrink_wrap_dyn(&group_ty, &bundle).expect("the defaults are of the struct");
    group.model = bundle.to_ww_bytes_owned().expect("a bundle is written");
    group
}

/// The most memory this process had resident so far, in KiB.
#[cfg(target_os = "linux")]
fn peak_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux has the file");
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:")).expect("the peak is there");
    line.trim().trim_end_matches("kB").trim().parse().expect("the peak is a number")
}

/// A few KiB of empty objects times a large default would be 256 MiB: the field is refused before it takes them.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "MOD-6: needs a bound on defaults in wire_weaver"]
fn many_empty_objects_times_a_large_default_end_in_an_error_not_in_memory() {
    const PEAK_KIB_MAX: u64 = 192 << 10;
    let model = GroupModel::read(&padded_group(64 << 10)).expect("the padded group has a good model");
    let one = model.merge(&[json_layer(Source::Use, r#"{"rows": [{}]}"#)]).expect("an object");
    assert_eq!(one.dropped, [], "a single default is taken");

    let text = format!(r#"{{"rows": [{}{{}}]}}"#, "{},".repeat(4095));
    let merged = model.merge(&[json_layer(Source::Use, &text)]).expect("an object");
    assert_eq!(dropped(&merged), [(Source::Use, "rows")]);
    assert_eq!(&merged.value, model.defaults());
    let peak = peak_kib();
    assert!(peak < PEAK_KIB_MAX, "{peak} KiB");
}

/// Two groups as a person may have formatted them, one of a module that is not installed.
const GROUPS: &str = "{\n  \"org.gone\" : { \"a\" :1.0e0,\t\"b\": [ \"}\\\"\", {} ] } ,\n  \"tech.vhrd.trial\": {\"digits\": 3}\n}\n";

#[test]
fn an_untouched_group_keeps_its_text_byte_for_byte() {
    let mut groups = GroupTexts::parse(GROUPS).expect("two objects");
    assert_eq!(groups.to_text(), GROUPS);
    assert_eq!(groups.get("org.gone"), Some("{ \"a\" :1.0e0,\t\"b\": [ \"}\\\"\", {} ] }"));

    groups.set("tech.vhrd.trial", Some(r#"{"digits":4}"#.into())).expect("an object");
    assert_eq!(groups.to_text(), GROUPS.replace("{\"digits\": 3}", "{\"digits\":4}"));
}

#[test]
fn a_new_group_goes_to_the_end_and_a_removed_one_leaves_the_others() {
    let mut groups = GroupTexts::parse(GROUPS).expect("two objects");
    groups.set("a.first", Some("{}".into())).expect("an object");
    let text = groups.to_text();
    let place = |id: &str| text.find(id).unwrap_or_else(|| panic!("{id} is in {text}"));
    assert!(
        place("org.gone") < place("tech.vhrd.trial") && place("tech.vhrd.trial") < place("a.first"),
        "{text}"
    );
    assert_eq!(GroupTexts::parse(&text), Ok(groups.clone()));

    groups.set("tech.vhrd.trial", None).expect("nothing to refuse");
    groups.set("a.first", None).expect("nothing to refuse");
    assert_eq!(groups.get("tech.vhrd.trial"), None);
    let text = groups.to_text();
    let read = GroupTexts::parse(&text).expect("still an object");
    assert_eq!(read.get("org.gone"), Some("{ \"a\" :1.0e0,\t\"b\": [ \"}\\\"\", {} ] }"));
}

#[test]
fn no_groups_are_an_empty_object() {
    assert_eq!(GroupTexts::default().to_text(), "{}");
    assert_eq!(GroupTexts::parse(""), Ok(GroupTexts::default()));
    let mut groups = GroupTexts::parse(" { } ").expect("an object");
    assert_eq!(groups.to_text(), " { } ");
    groups.set("a \"b\"", Some(" {} ".into())).expect("an object");
    let read = GroupTexts::parse(&groups.to_text()).expect("the id is escaped");
    assert_eq!(read.get("a \"b\""), Some("{}"));
}

#[test]
fn a_text_that_is_no_object_of_objects_is_refused() {
    let deep = format!(r#"{{"a": {{"x": {}{}}}}}"#, "[".repeat(100_000), "]".repeat(100_000));
    let long = format!(r#"{{"a": {{"x": "{}"}}}}"#, "x".repeat(4 << 20));
    for text in ["[]", "{", r#"{"a": 5}"#, r#"{"a": {}} x"#, r#"{"a": {}, "a": {}}"#, &deep, &long] {
        let start: String = text.chars().take(40).collect();
        let refused = GroupTexts::parse(text).expect_err(&start);
        assert!(refused.to_string().len() < 200, "{start}: {refused}");
    }
}

#[test]
fn a_text_that_would_break_the_other_groups_is_not_set() {
    let mut groups = GroupTexts::parse(GROUPS).expect("two objects");
    for text in ["", "{", "5", "{}, \"b\": {}"] {
        groups.set("tech.vhrd.trial", Some(text.into())).expect_err(text);
    }
    assert_eq!(groups.to_text(), GROUPS);
}
