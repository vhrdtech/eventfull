//! The settings of a group over their layers (MOD-6).

use std::collections::BTreeMap;
use std::error::Error;

use eventfull_module_api::{INITIAL_MAX, MODEL_MAX, SettingsGroupOwned, misleads};
use eventfull_module_host::{GroupModel, GroupTexts, Layer, LayerError, LayerText, Merged, ModelError, Source};
use eventfull_module_trial::group;
use eventfull_module_trial_api::bundle::SOURCE_BUNDLE;
use eventfull_module_trial_api::{Ending, TrialSettingsOwned};
use proptest::prelude::*;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrap, SerializeShrinkWrapOwned, UNib32};
use toml_edit::{DocumentMut, Table};
use ww_self::{
    ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, ItemStructOwned, Length, NumericAnyType, NumericBaseType, TypeLocationOwned,
    TypeOwned, ValueOwned,
};
use ww_si::Second;
use ww_version::{FullVersion, Version};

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

/// A struct of `fields`.
fn named(fields: Vec<(&str, ValueOwned)>) -> ValueOwned {
    ValueOwned::Struct {
        fields: FieldsValueOwned::Named(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()),
    }
}

/// The value of a `Limits` in [nested_group].
fn limits_value((header, digits): (bool, Option<u8>)) -> ValueOwned {
    let digits = digits.map(|digits| Box::new(ValueOwned::Numeric(digits.into())));
    named(vec![("header", ValueOwned::Bool(header)), ("digits", ValueOwned::Option(digits))])
}

/// The value of [nested_group].
fn nested_value(separator: &str, limits: (bool, Option<u8>), extra: Option<(bool, Option<u8>)>) -> ValueOwned {
    named(vec![
        ("separator", ValueOwned::String(separator.into())),
        ("limits", limits_value(limits)),
        ("extra", ValueOwned::Option(extra.map(|extra| Box::new(limits_value(extra))))),
    ])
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
    limits.ident = "NestedLimits".into();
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

    let initial = nested_value(",", (true, None), None);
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
        pause: Second::milli(5u8),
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
            pause: Second::milli(5u8),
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
    let merged = trial()
        .merge(&[json_layer(Source::Project, r#"{"\u001b[2J\u202e\u200e\u200f\u061c": 1}"#)])
        .expect("an object");
    let names: Vec<_> = merged.dropped.iter().map(|dropped| dropped.field.as_str()).collect();
    assert_eq!(names, [" [2J    "]);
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
fn an_optional_struct_with_an_unknown_field_counts_and_is_not_lost() {
    let model = nested();
    let mut file = toml("[extra]\nheader = true\nrows = 1\n");
    let merged = model.merge(&[toml_layer(Source::Program, &file)]).expect("a good file");
    assert_eq!(merged.value, nested_value(",", (true, None), Some((true, None))));
    assert_eq!(dropped(&merged), [(Source::Program, "extra.rows")]);
    let sources = ["extra", "extra.header", "extra.digits"].map(|path| (path, Source::Program));
    assert_eq!(merged.from, from(&sources));

    // the person changes something else
    let wanted = nested_value("|", (true, None), Some((true, None)));
    model.write_toml(&mut file, model.defaults(), &wanted).expect("the value is of the group");
    let read = model.merge(&[toml_layer(Source::Program, &file)]).expect("what was written");
    assert_eq!(read.value, wanted, "{file}");
    let text = model
        .write_json(None, model.defaults(), &wanted)
        .expect("the value is of the group")
        .expect("it differs");
    assert_eq!(over_defaults(&model, &text), wanted, "{text}");
}

#[test]
fn an_optional_struct_that_did_not_count_stays_in_the_file() {
    let model = nested();
    for extra in ["digits = 1", "header = \"maybe\" # or not\ndigits = 1", "digits = 1\nrows = 5"] {
        let text = format!("separator = \",\"\n\n# how far\n[extra]\n{extra}\n\n[limits]\ndigits = 2\n");
        let mut file = toml(&text);
        let merged = model.merge(&[toml_layer(Source::Program, &file)]).expect("a good file");
        assert_eq!(merged.value, nested_value(",", (true, Some(2)), None));
        assert!(dropped(&merged).contains(&(Source::Program, "extra")), "{extra}: {:?}", merged.dropped);

        let wanted = nested_value("|", (true, Some(2)), None);
        model.write_toml(&mut file, model.defaults(), &wanted).expect("the value is of the group");
        assert_eq!(file.to_string(), text.replace("\",\"", "\"|\""));
    }
}

#[test]
fn an_optional_struct_that_did_not_count_stays_in_the_object() {
    let model = nested();
    for extra in [r#"{"digits":1}"#, r#"{"header":"maybe","digits":1}"#, r#"{"rows":5,"digits":1}"#] {
        let old = format!(r#"{{"extra": {extra}, "limits": {{"digits": 2}}}}"#);
        let merged = model.merge(&[json_layer(Source::Project, &old)]).expect("an object");
        assert_eq!(merged.value, nested_value(",", (true, Some(2)), None));
        assert!(dropped(&merged).contains(&(Source::Project, "extra")), "{extra}: {:?}", merged.dropped);

        // the person changes something else
        let wanted = nested_value("|", (true, Some(2)), None);
        let text = model.write_json(Some(&old), model.defaults(), &wanted).expect("the value is of the group");
        let expected = format!(r#"{{"separator":"|","limits":{{"digits":2}},"extra":{extra}}}"#);
        assert_eq!(text.as_deref(), Some(expected.as_str()));
        let read = model.merge(&[json_layer(Source::Project, &expected)]).expect("what was written");
        assert_eq!(read.value, wanted);

        // back to the defaults: the rest goes, the struct stays
        let text = model.write_json(Some(&old), model.defaults(), model.defaults()).expect("the value is of the group");
        assert_eq!(text, Some(format!(r#"{{"extra":{extra}}}"#)));

        // the person sets the struct itself
        let wanted = nested_value(",", (true, None), Some((false, None)));
        let text = model.write_json(Some(&old), model.defaults(), &wanted).expect("the value is of the group");
        assert_eq!(text.as_deref(), Some(r#"{"extra":{"header":false,"digits":null}}"#));
    }
}

#[test]
fn an_object_that_counted_leaves_nothing_behind() {
    let model = nested();
    let old = r#"{"separator": ";", "limits": {"digits": 2}, "extra": {"header": true}}"#;
    let text = model.write_json(Some(old), model.defaults(), model.defaults()).expect("the value is of the group");
    assert_eq!(text, None);
    let below = over_defaults(&model, r#"{"extra": {"header": true}}"#);
    let text = model.write_json(Some("{}"), &below, model.defaults()).expect("the value is of the group");
    assert_eq!(text.as_deref(), Some(r#"{"extra":null}"#));
}

#[test]
fn an_old_text_that_is_no_layer_is_not_replaced() {
    let model = nested();
    let refused = model.write_json(Some("{\"extra\": "), model.defaults(), model.defaults());
    assert!(matches!(refused, Err(LayerError::NotFields { source: Source::Project, .. })), "{refused:?}");
}

#[test]
fn what_stays_and_what_is_new_are_not_too_long_together() {
    let model = nested();
    let old = format!(r#"{{"extra": {{"digits": "{}"}}}}"#, "x".repeat(200 << 10));
    let wanted = nested_value(&"x".repeat(60 << 10), (true, None), None);
    let refused = model.write_json(Some(&old), model.defaults(), &wanted);
    assert_eq!(refused, Err(LayerError::TooLong { source: Source::Project }));
}

#[test]
fn a_time_is_read_with_its_unit_in_each_layer() {
    let model = trial();
    let times = [
        ("7 ms", Second::milli(7u8)),
        ("7000 µs", Second::milli(7u8)),
        ("2 s", Second::base(2u8)),
        // a fraction is a float
        ("0.005 s", Second::base(0.005_f32)),
    ];
    for (text, expected) in times {
        let program = toml(&format!("pause = \"{text}\"\n"));
        let merged = model.merge(&[toml_layer(Source::Program, &program)]).expect("a good file");
        assert_eq!(merged.dropped, [], "{text}");
        assert_eq!(settings(&merged).pause, expected, "{text}");
        assert_eq!(merged.from, from(&[("pause", Source::Program)]));

        for source in [Source::Project, Source::Use] {
            let json = format!(r#"{{"pause": "{text}"}}"#);
            let merged = model.merge(&[json_layer(source, &json)]).expect("an object");
            assert_eq!(merged.dropped, [], "{text}");
            assert_eq!(settings(&merged).pause, expected, "{text}");
            assert_eq!(merged.from, from(&[("pause", source)]));
        }
    }
}

#[test]
fn a_time_with_a_wrong_unit_or_none_is_dropped() {
    let model = trial();
    // JSON and TOML write these the same
    for wrong in ["5", "0.005", "\"5\"", "\"5 V\"", "\"5 parsec\"", "\"ms\"", "\"\"", "true", "[]"] {
        let program = toml(&format!("separator = \";\"\npause = {wrong}\n"));
        let project = format!(r#"{{"digits": 1, "pause": {wrong}}}"#);
        let merged = model
            .merge(&[toml_layer(Source::Program, &program), json_layer(Source::Project, &project)])
            .expect("a wrong field is no error");
        assert_eq!(dropped(&merged), [(Source::Program, "pause"), (Source::Project, "pause")], "{wrong}");
        let read = settings(&merged);
        assert_eq!((read.separator.as_str(), read.digits), (";", Some(1)), "{wrong}: the others count");
        assert_eq!(read.pause, Second::milli(5u8), "{wrong}");
    }
}

#[test]
fn a_time_without_its_unit_says_how_to_write_it() {
    let merged = trial().merge(&[json_layer(Source::Use, r#"{"pause": 5}"#)]).expect("an object");
    let why = merged.dropped.first().map(|dropped| dropped.why.as_str()).expect("the time is dropped");
    assert!(why.contains("without its unit"), "{why}");
}

#[test]
fn write_toml_keeps_the_comment_of_a_time() {
    let model = trial();
    let mut file = toml("# for a slow printer\npause   =  '7000 µs' # measured\nheader = false\n");
    let mut wanted = settings(&model.merge(&[toml_layer(Source::Program, &file)]).expect("a good file"));
    wanted.header = true;
    model
        .write_toml(&mut file, model.defaults(), &value(&model, &wanted))
        .expect("the value is of the group");
    assert!(file.to_string().starts_with("# for a slow printer\npause   =  '7000 µs' # measured\n"), "{file}");

    wanted.pause = Second::milli(20u8);
    model
        .write_toml(&mut file, model.defaults(), &value(&model, &wanted))
        .expect("the value is of the group");
    assert!(file.to_string().starts_with("# for a slow printer\npause   =  \"20 ms\" # measured\n"), "{file}");
    assert_eq!(settings(&model.merge(&[toml_layer(Source::Program, &file)]).expect("what was written")), wanted);
}

/// An app can hold the same time in a wider number than the text reads back into.
#[test]
fn an_equal_time_in_another_number_type_is_not_written_again() {
    let model = trial();
    let mut wanted = settings(&model.merge(&[]).expect("nothing to go wrong"));
    wanted.pause = Second::milli(5u32);
    let wider = value(&model, &wanted);
    assert_ne!(&wider, model.defaults(), "the bytes differ");
    let mut file = DocumentMut::new();
    model.write_toml(&mut file, model.defaults(), &wider).expect("the value is of the group");
    assert_eq!(file.to_string(), "");
    assert_eq!(model.write_json(None, model.defaults(), &wider), Ok(None));

    let mut file = toml("pause = '5 ms' # slow\n");
    model.write_toml(&mut file, model.defaults(), &wider).expect("the value is of the group");
    assert_eq!(file.to_string(), "pause = '5 ms' # slow\n");
}

#[test]
fn write_json_writes_a_time_with_its_unit() {
    let model = trial();
    let mut wanted = settings(&model.merge(&[]).expect("nothing to go wrong"));
    wanted.pause = Second::milli(20u8);
    let text = model
        .write_json(None, model.defaults(), &value(&model, &wanted))
        .expect("the value is of the group");
    assert_eq!(text.as_deref(), Some(r#"{"pause":"20 ms"}"#));
}

#[test]
fn an_error_does_not_repeat_a_long_value_or_steer_the_terminal() {
    let model = trial();
    let wrong = named(vec![("\u{1b}[2J\u{202e}", ValueOwned::String("\u{202e}x".repeat(100_000)))]);
    let refused = model.write_json(None, model.defaults(), &wrong).expect_err("no settings").to_string();
    assert!(refused.len() < 4096, "{} bytes", refused.len());
    assert!(!refused.contains(['\u{1b}', '\u{202e}']), "{refused:?}");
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
fn settings_too_long_for_a_request_are_refused() {
    let model = trial();
    let long = "x".repeat(INITIAL_MAX);
    let json = format!(r#"{{"separator": "{long}"}}"#);
    let project = json_layer(Source::Project, &json);
    assert_eq!(model.merge(&[project]), Err(LayerError::ValuesTooLong));
    let shorter = model
        .merge(&[project, json_layer(Source::Use, r#"{"separator": ";"}"#)])
        .expect("the long text is replaced");
    assert_eq!(settings(&shorter).separator, ";");

    let mut wanted = settings(&shorter);
    wanted.separator = long;
    let wanted = value(&model, &wanted);
    assert_eq!(model.write_json(None, model.defaults(), &wanted), Err(LayerError::ValuesTooLong));
    let mut file = toml("separator = \";\" # mine\n");
    assert_eq!(model.write_toml(&mut file, model.defaults(), &wanted), Err(LayerError::ValuesTooLong));
    assert_eq!(file.to_string(), "separator = \";\" # mine\n");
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
    let refused = model.write_json(None, model.defaults(), other.defaults());
    assert!(matches!(refused, Err(LayerError::Encode(_))), "{refused:?}");
}

#[test]
fn write_json_has_only_what_differs_in_the_order_of_the_module() {
    let model = trial();
    let wanted = TrialSettingsOwned {
        pause: Second::milli(5u8),
        separator: ",".into(),
        digits: Some(3),
        header: true,
        ending: Ending::CrLf,
    };
    let text = model
        .write_json(None, model.defaults(), &value(&model, &wanted))
        .expect("the value is of the group");
    assert_eq!(text.as_deref(), Some(r#"{"digits":3,"ending":"CrLf"}"#));
    assert_eq!(model.write_json(None, model.defaults(), model.defaults()), Ok(None));
    let back = model
        .write_json(None, &value(&model, &wanted), model.defaults())
        .expect("the value is of the group");
    assert_eq!(back.as_deref(), Some(r#"{"digits":null,"ending":"Lf"}"#));
}

#[test]
fn write_json_goes_into_nested_fields() {
    let model = nested();
    let wanted = over_defaults(&model, r#"{"limits": {"digits": 4}}"#);
    let text = model.write_json(None, model.defaults(), &wanted).expect("the value is of the group");
    assert_eq!(text.as_deref(), Some(r#"{"limits":{"digits":4}}"#));
}

proptest! {
    /// Whatever the settings below and above, what is written over the one gives the other. They are compared as the module
    /// reads them: a time is read back into the narrowest number.
    #[test]
    fn what_is_written_merges_back(
        below in (".*", any::<Option<u8>>(), any::<bool>(), any::<bool>(), (any::<u32>(), any::<bool>())),
        above in (".*", any::<Option<u8>>(), any::<bool>(), any::<bool>(), (any::<u32>(), any::<bool>())),
    ) {
        let model = trial();
        let random = |(separator, digits, header, is_long, (time, is_micro)): (String, Option<u8>, bool, bool, (u32, bool))| {
            let ending = if is_long { Ending::CrLf } else { Ending::Lf };
            let pause = if is_micro { Second::micro(time) } else { Second::milli(time) };
            TrialSettingsOwned { separator, digits, header, ending, pause }
        };
        let (below, wanted) = (value(&model, &random(below)), random(above));
        let above = value(&model, &wanted);
        let base = model.write_json(None, model.defaults(), &below).expect("of the group").unwrap_or_else(|| "{}".into());

        let text = model.write_json(None, &below, &above).expect("of the group");
        prop_assert_eq!(text.is_none(), below == above);
        let text = text.unwrap_or_else(|| "{}".into());
        let merged = model.merge(&[json_layer(Source::Project, &base), json_layer(Source::Use, &text)]).expect("two objects");
        prop_assert_eq!(settings(&merged), wanted.clone());
        prop_assert!(merged.dropped.is_empty());

        let mut file = DocumentMut::new();
        model.write_toml(&mut file, model.defaults(), &above).expect("of the group");
        let read = toml(&file.to_string());
        let merged = model.merge(&[toml_layer(Source::Program, &read)]).expect("a table");
        prop_assert_eq!(settings(&merged), wanted);
    }

    /// [what_is_written_merges_back] with structs in the group, one of them optional, and with line ends in a text.
    #[test]
    fn what_is_written_into_nested_fields_merges_back(
        below in ("(?s).*", any::<(bool, Option<u8>)>(), any::<Option<(bool, Option<u8>)>>()),
        above in ("(?s).*", any::<(bool, Option<u8>)>(), any::<Option<(bool, Option<u8>)>>()),
    ) {
        let model = nested();
        let (below, above) = (nested_value(&below.0, below.1, below.2), nested_value(&above.0, above.1, above.2));
        let base = model.write_json(None, model.defaults(), &below).expect("of the group").unwrap_or_else(|| "{}".into());
        let base = json_layer(Source::Program, &base);

        let text = model.write_json(None, &below, &above).expect("of the group");
        prop_assert_eq!(text.is_none(), below == above);
        let text = text.unwrap_or_else(|| "{}".into());
        let merged = model.merge(&[base, json_layer(Source::Use, &text)]).expect("two objects");
        prop_assert_eq!(&merged.value, &above);
        prop_assert!(merged.dropped.is_empty());

        // a new file over the one below, then one that already has other values
        let mut over = DocumentMut::new();
        model.write_toml(&mut over, &below, &above).expect("of the group");
        let read = toml(&over.to_string());
        let merged = model.merge(&[base, toml_layer(Source::Project, &read)]).expect("an object and a table");
        prop_assert_eq!(&merged.value, &above);
        prop_assert!(merged.dropped.is_empty());

        let mut file = DocumentMut::new();
        model.write_toml(&mut file, model.defaults(), &below).expect("of the group");
        model.write_toml(&mut file, model.defaults(), &above).expect("of the group");
        let read = toml(&file.to_string());
        let merged = model.merge(&[toml_layer(Source::Program, &read)]).expect("a table");
        prop_assert_eq!(&merged.value, &above);
        prop_assert!(merged.dropped.is_empty());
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
fn changed_group(change: impl FnOnce(&mut ApiBundleOwned)) -> SettingsGroupOwned {
    let mut group = nested_group();
    let mut bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).expect("the nested model is a bundle");
    change(&mut bundle);
    group.model = bundle.to_ww_bytes_owned().expect("a bundle is written");
    group
}

/// What is wrong with a [changed_group].
fn changed_types(change: impl FnOnce(&mut ApiBundleOwned)) -> ModelError {
    GroupModel::read(&changed_group(change)).expect_err("the model is wrong")
}

/// The struct `name` of `bundle`.
fn struct_mut<'b>(bundle: &'b mut ApiBundleOwned, name: &str) -> &'b mut ItemStructOwned {
    bundle
        .types
        .iter_mut()
        .find_map(|location| match location {
            TypeLocationOwned::InLine { ty: TypeOwned::Struct(item), .. } if item.ident == name => Some(item),
            _ => None,
        })
        .expect("the bundle has the struct")
}

/// The named fields of `item`.
fn fields_mut(item: &mut ItemStructOwned) -> &mut Vec<FieldOwned> {
    match &mut item.fields {
        FieldsOwned::Named(fields) => fields,
        other => panic!("no named fields: {other:?}"),
    }
}

/// The fields of the group's own struct.
fn own_fields(bundle: &mut ApiBundleOwned) -> &mut Vec<FieldOwned> {
    fields_mut(struct_mut(bundle, "Nested"))
}

/// [nested_group] with another type and default for its first field, `separator`.
fn first_field(change: impl FnOnce(&mut ApiBundleOwned) -> (TypeOwned, ValueOwned)) -> SettingsGroupOwned {
    let mut group = nested_group();
    let mut bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).expect("the nested model is a bundle");
    let (ty, default) = change(&mut bundle);
    own_fields(&mut bundle).first_mut().expect("the group has fields").ty = ty;
    let initial = named(vec![
        ("separator", default),
        ("limits", limits_value((true, None))),
        ("extra", ValueOwned::Option(None)),
    ]);
    let group_ty = TypeOwned::Struct(struct_mut(&mut bundle, "Nested").clone());
    group.initial = initial.ser_shrink_wrap_dyn(&group_ty, &bundle).expect("the defaults are of the struct");
    group.model = bundle.to_ww_bytes_owned().expect("a bundle is written");
    group
}

#[test]
fn a_value_equal_to_the_one_below_is_written_though_its_bytes_differ() {
    let group = first_field(|bundle| {
        let mut bytes = [0; 16];
        let bytes = NumericAnyType::Base(NumericBaseType::F32).to_ww_bytes(&mut bytes).expect("a small type");
        let ty = TypeOwned::NumericAny(DeserializeShrinkWrapOwned::from_ww_bytes_owned(bytes).expect("the type is read back"));
        let zero = ValueOwned::default(&ty, bundle).expect("a float has a default");
        (ty, zero)
    });
    let model = GroupModel::read(&group).expect("a good model");
    let below = over_defaults(&model, r#"{"separator": -0.0}"#);
    let mut file = DocumentMut::new();
    model.write_toml(&mut file, &below, model.defaults()).expect("minus zero is zero");
    assert_eq!(file.to_string(), "");
}

#[test]
fn an_option_in_a_box_can_be_unset() {
    let group = first_field(|bundle| {
        let option = TypeOwned::Option { some_ty: group_byte(bundle) };
        (TypeOwned::Box(Box::new(option)), ValueOwned::Option(None))
    });
    let model = GroupModel::read(&group).expect("a good model");
    let program = toml("separator = 3\n");
    let below = model.merge(&[toml_layer(Source::Program, &program)]).expect("a good file");
    assert_eq!(below.dropped, []);
    assert_ne!(&below.value, model.defaults());

    let mut above = DocumentMut::new();
    model.write_toml(&mut above, &below.value, model.defaults()).expect("the value is of the group");
    assert_eq!(above.to_string(), "separator = { unset_to_none = true }\n");
    let merged = model
        .merge(&[toml_layer(Source::Program, &program), toml_layer(Source::Project, &above)])
        .expect("two tables");
    assert_eq!(&merged.value, model.defaults());
    assert_eq!(merged.dropped, []);
    assert_eq!(merged.from, from(&[("separator", Source::Project)]));
}

#[test]
fn defaults_without_a_text_are_refused_with_their_cause() {
    let group = first_field(|bundle| {
        // what is called a quantity but has no number
        let crate_idx = UNib32(u32::try_from(bundle.ext_crates.len()).expect("a bundle has few crates"));
        bundle.ext_crates.push(FullVersion::new("ww_si", Version::new(0, 2, 0)).make_owned());
        let mut quantity = struct_mut(bundle, "NestedLimits").clone();
        quantity.ident = "AnyQuantity".into();
        quantity.crate_idx = crate_idx;
        fields_mut(&mut quantity).truncate(1);
        let type_idx = UNib32(u32::try_from(bundle.types.len()).expect("a bundle has few types"));
        bundle.types.push(TypeLocationOwned::InLine { ty: TypeOwned::Struct(quantity), crate_idx });
        (TypeOwned::OutOfLine { type_idx }, named(vec![("header", ValueOwned::Bool(true))]))
    });
    let refused = GroupModel::read(&group).expect_err("the default has no text");
    assert!(matches!(refused, ModelError::Defaults(_)), "{refused:?}");
    assert!(refused.source().is_some());
}

/// A field left out of the defaults is filled in: a few bytes can ask for a lot of memory.
#[test]
fn defaults_that_take_too_much_memory_are_refused() {
    let refused = changed_types(|bundle| {
        let byte = group_byte(bundle);
        let fields = own_fields(bundle);
        let pad = FieldOwned {
            ident: Some("pad".into()),
            default: Some(ValueOwned::Bool(false)),
            ty: TypeOwned::Array { len: Length::Fixed(UNib32(64 << 10)), ty: byte },
            ..fields.first().expect("the group has fields").clone()
        };
        fields.push(pad);
    });
    assert!(matches!(refused, ModelError::DefaultsTooLarge), "{refused:?}");
}

#[test]
fn a_model_that_refers_to_no_type_is_refused() {
    let refused = changed_types(|bundle| {
        for field in own_fields(bundle) {
            field.ty = TypeOwned::OutOfLine { type_idx: UNib32(9999) };
        }
    });
    assert!(matches!(refused, ModelError::Types(_)), "{refused:?}");
}

/// An app may print the whole chain of causes.
#[test]
fn the_causes_of_a_refused_model_can_not_steer_the_terminal() {
    let refused = changed_types(|bundle| {
        let at = bundle
            .types
            .iter()
            .position(
                |location| matches!(location, TypeLocationOwned::InLine { ty: TypeOwned::Struct(item), .. } if item.ident == "NestedLimits"),
            )
            .expect("the group has the struct");
        let limits = struct_mut(bundle, "NestedLimits");
        limits.ident = format!("\u{1b}[2J\u{202e}{}", "x".repeat(10_000));
        // a type that contains itself is refused by its name
        let type_idx = UNib32(u32::try_from(at).expect("a bundle has few types"));
        fields_mut(limits).first_mut().expect("the struct has fields").ty = TypeOwned::OutOfLine { type_idx };
    });
    assert!(matches!(refused, ModelError::Types(_)), "{refused}");
    let mut cause: Option<&dyn Error> = Some(&refused);
    let mut said = vec![];
    while let Some(error) = cause {
        said.push(error.to_string());
        cause = error.source();
    }
    assert!(said.iter().any(|text| text.contains("[2J")), "the name is in no cause: {said:?}");
    assert!(said.iter().all(|text| text.len() < 2048 && !text.contains(misleads)), "{said:?}");
}

#[test]
fn a_field_name_that_makes_paths_ambiguous_or_misleads_is_refused() {
    let long = "x".repeat(129);
    let hidden = ["a\u{1b}b", "rows\u{3164}", "\u{115f}", "rows\u{ffa0}", long.as_str()];
    for name in ["", "limits.header", "unset_to_none", "use_parent", "separator"].into_iter().chain(hidden) {
        let refused = changed_types(|bundle| {
            if let Some(field) = own_fields(bundle).last_mut() {
                field.ident = Some(name.to_owned());
            }
        });
        assert!(matches!(refused, ModelError::FieldName(_)), "{name:?}: {refused:?}");
    }
}

#[test]
fn a_field_name_of_128_bytes_or_in_another_script_is_taken() {
    for name in ["x".repeat(128), "größe_列".to_owned()] {
        let group = changed_group(|bundle| own_fields(bundle).last_mut().expect("the group has fields").ident = Some(name.clone()));
        GroupModel::read(&group).expect("a good name");
    }
}

#[test]
fn a_variant_name_that_misleads_or_is_too_long_is_refused() {
    for name in [String::new(), "Lf\u{3164}".into(), "Lf\u{202e}".into(), "x".repeat(129)] {
        let refused = changed_types(|bundle| {
            let ending = bundle.types.iter_mut().find_map(|location| match location {
                TypeLocationOwned::InLine { ty: TypeOwned::Enum(item), .. } if item.ident == "Ending" => Some(item),
                _ => None,
            });
            let variants = &mut ending.expect("the bundle has the enum").variants;
            variants.first_mut().expect("the enum has variants").ident.clone_from(&name);
        });
        assert!(matches!(refused, ModelError::VariantName(_)), "{name:?}: {refused:?}");
        assert!(!refused.to_string().contains(misleads), "{refused}");
    }
}

#[test]
fn a_wrong_field_name_in_the_type_of_a_field_is_refused() {
    for name in ["limits.header", "unset_to_none", "header"] {
        let refused = changed_types(|bundle| {
            let mut limits = struct_mut(bundle, "NestedLimits").clone();
            if let Some(field) = fields_mut(&mut limits).last_mut() {
                field.ident = Some(name.to_owned());
            }
            if let Some(field) = own_fields(bundle).first_mut() {
                field.ty = TypeOwned::Struct(limits);
            }
        });
        assert!(matches!(refused, ModelError::FieldName(_)), "{name:?}: {refused:?}");
    }
}

/// The type `u8`, as the field `digits` is an option of it.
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

/// [nested_group] with more fields, which `fields` makes of the type `Row`: each a name, its type and its default.
///
/// `Row` is a struct whose one field is an array of `len` items of the type that `item` gives, and has a default.
fn row_group(
    len: u32,
    item: impl FnOnce(&ApiBundleOwned) -> Box<TypeOwned>,
    fields: impl FnOnce(TypeOwned) -> Vec<(String, TypeOwned, ValueOwned)>,
) -> SettingsGroupOwned {
    let mut group = nested_group();
    let mut bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).expect("the nested model is a bundle");
    let at = UNib32(u32::try_from(bundle.types.len()).expect("a bundle has few types"));
    let Some(TypeLocationOwned::InLine { ty: TypeOwned::Struct(nested), crate_idx }) = bundle.types.last().cloned() else {
        panic!("the group's struct is the last type")
    };
    let flag = own_fields(&mut bundle).first().expect("the group has fields").clone();
    let pad = FieldOwned {
        ident: Some("pad".into()),
        default: Some(ValueOwned::Bool(false)),
        ty: TypeOwned::Array { len: Length::Fixed(UNib32(len)), ty: item(&bundle) },
        ..flag.clone()
    };
    let mut initial = self::nested().defaults().clone();
    let ValueOwned::Struct { fields: FieldsValueOwned::Named(defaults) } = &mut initial else {
        panic!("the defaults are a struct")
    };
    for (name, ty, default) in fields(TypeOwned::OutOfLine { type_idx: at }) {
        own_fields(&mut bundle).push(FieldOwned { ident: Some(name.clone()), ty, ..flag.clone() });
        defaults.push((name, default));
    }
    let Some(TypeLocationOwned::InLine { ty: group_ty, .. }) = bundle.types.last().cloned() else {
        panic!("the group's struct is still the last type")
    };
    let mut row = nested;
    row.ident = "Row".into();
    row.fields = FieldsOwned::Named(vec![pad]);
    bundle.types.push(TypeLocationOwned::InLine { ty: TypeOwned::Struct(row), crate_idx });

    group.initial = initial.ser_shrink_wrap_dyn(&group_ty, &bundle).expect("the defaults are of the struct");
    group.model = bundle.to_ww_bytes_owned().expect("a bundle is written");
    group
}

/// The names `a0`, `a1` and so on of the optional rows of [large_rows].
fn row_names(count: usize) -> Vec<String> {
    (0..count).map(|at| format!("a{at}")).collect()
}

/// A group with `count` optional rows. One that is set takes 4 KiB in a request and 1.5 MiB of memory or more: a truth
/// value is one bit there and at least 48 bytes here.
fn large_rows(count: usize) -> GroupModel {
    let fields = |row: TypeOwned| {
        let optional = |name| (name, TypeOwned::Option { some_ty: Box::new(row.clone()) }, ValueOwned::Option(None));
        row_names(count).into_iter().map(optional).collect()
    };
    let group = row_group(32 << 10, |_| Box::new(TypeOwned::Bool), fields);
    GroupModel::read(&group).expect("a group with rows has a good model")
}

/// A layer that sets the first `count` rows of [large_rows].
fn set_rows(count: usize) -> String {
    let set: Vec<_> = row_names(count).iter().map(|name| format!(r#""{name}": {{}}"#)).collect();
    format!("{{{}}}", set.join(", "))
}

/// Each field is within the limit of one decode, and all of them are within the length of a request.
#[test]
fn fields_that_take_too_much_memory_together_are_dropped() {
    const COUNT: usize = 15;
    let model = large_rows(COUNT);
    let merged = model.merge(&[json_layer(Source::Project, &set_rows(COUNT))]).expect("the rest counts");
    let names = row_names(COUNT);
    let (kept, left_out) = names.split_at(COUNT - merged.dropped.len());
    assert!(!kept.is_empty() && !left_out.is_empty(), "{:?}", merged.dropped);
    assert!(kept.iter().all(|name| merged.from.contains_key(name)), "{:?}", merged.from);
    assert!(left_out.iter().all(|name| !merged.from.contains_key(name)), "{:?}", merged.from);
    let expected: Vec<_> = left_out.iter().map(|name| (Source::Project, name.as_str())).collect();
    assert_eq!(dropped(&merged), expected);
    assert!(merged.dropped.iter().all(|dropped| dropped.why.contains("memory")), "{:?}", merged.dropped);
}

/// Two layers that set the same rows, with one between that unsets them, take the memory of one.
#[test]
fn a_replaced_value_does_not_count_for_the_memory() {
    // three quarters of what there is room for
    let count = (16 << 20) / ((32 << 10) * size_of::<ValueOwned>()) * 3 / 4;
    let model = large_rows(count);
    let set = set_rows(count);
    let merged = model
        .merge(&[
            json_layer(Source::Program, &set),
            json_layer(Source::Project, &set.replace("{}", "null")),
            json_layer(Source::Use, &set),
        ])
        .expect("three objects");
    assert_eq!(merged.dropped, []);
    assert!(row_names(count).iter().all(|name| merged.from.get(name) == Some(&Source::Use)), "{:?}", merged.from);
}

/// [row_group] with a list, `rows`, of rows of `pad_bytes`.
#[cfg(target_os = "linux")]
fn padded_group(pad_bytes: u32) -> SettingsGroupOwned {
    let rows = |row| vec![("rows".to_owned(), TypeOwned::Vec(Box::new(row)), ValueOwned::Vec(vec![]))];
    row_group(pad_bytes, group_byte, rows)
}

/// The most memory this process had resident so far, in KiB.
#[cfg(target_os = "linux")]
fn peak_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux has the file");
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:")).expect("the peak is there");
    line.trim().trim_end_matches("kB").trim().parse().expect("the peak is a number")
}

/// Some KiB of empty objects times a large default would be 256 MiB in a request, and more here: the field is refused before it takes them.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "MOD-6: needs a bound on defaults in wire_weaver"]
fn many_empty_objects_times_a_large_default_end_in_an_error_not_in_memory() {
    const PEAK_KIB_MAX: u64 = 192 << 10;
    let model = GroupModel::read(&padded_group(32 << 10)).expect("the padded group has a good model");
    let one = model.merge(&[json_layer(Source::Use, r#"{"rows": [{}]}"#)]).expect("an object");
    assert_eq!(one.dropped, [], "a single default is taken");

    let text = format!(r#"{{"rows": [{}{{}}]}}"#, "{},".repeat(8191));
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

#[test]
fn a_group_that_makes_the_text_of_all_too_long_is_not_set() {
    let mut groups = GroupTexts::default();
    let long = format!(r#"{{"a": "{}"}}"#, "x".repeat((256 << 10) - 64));
    for at in 0..16 {
        groups.set(&format!("g{at}"), Some(long.clone())).expect("4 MiB are taken");
    }
    let before = groups.clone();
    groups.set("g16", Some(long)).expect_err("more than 4 MiB");
    assert_eq!(groups, before);
    assert_eq!(GroupTexts::parse(&groups.to_text()), Ok(groups));
}
