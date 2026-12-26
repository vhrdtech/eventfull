//! What the file says beside its columns: JSON texts in its metadata.

use eventfull_export_module::Cell;
use eventfull_export_module::api::{Clock, FactOwned, Ratio, ScalarOwned, Scale};
use eventfull_export_module::settings::{DecimalSign, TimeForm, ValueSettings};
use eventfull_export_module::text::Wording;
use serde_json::{Value, json};

/// The wording of the facts of a track on `clock`: exact, times as dates where the clock has one.
pub(crate) fn words(clock: Clock) -> Wording {
    let dates = ValueSettings { time: TimeForm::Absolute, ..ValueSettings::default() };
    Wording::new(clock, dates, DecimalSign::Point).exact()
}

/// `facts` as a JSON list, in their order: two may have the same name.
pub(crate) fn facts(facts: &[FactOwned], words: &Wording) -> Value {
    let fact = |fact: &FactOwned| {
        json!({
            "name": fact.name,
            "value": value(&fact.value, words),
            "unit": words.fact_unit(fact),
        })
    };
    facts.iter().map(fact).collect()
}

/// `value` as JSON: a number that JSON readers may round is a text, one not recorded null.
fn value(value: &ScalarOwned, words: &Wording) -> Value {
    let number = match value {
        ScalarOwned::Bool(yes) => return Value::Bool(*yes),
        ScalarOwned::Int(n) => i64::try_from(*n).ok().map(Value::from),
        ScalarOwned::F64(v) if v.is_finite() => Some(Value::from(*v)),
        ScalarOwned::Ratio { num, den } => Some(Value::from(fraction(*num, *den))),
        _ => None,
    };
    number.or_else(|| words.text(Cell::from(value)).map(Value::from)).unwrap_or(Value::Null)
}

/// `num/den`, or `num` alone over 1.
pub(crate) fn fraction(num: i128, den: u64) -> String {
    match den {
        1 => num.to_string(),
        den => format!("{num}/{den}"),
    }
}

/// `ratio` as a fraction.
pub(crate) fn rate(ratio: Ratio) -> String {
    fraction(ratio.num.into(), ratio.den)
}

/// The factor and the offset of `scale` as fractions.
pub(crate) fn scale(scale: Scale) -> [String; 2] {
    [
        fraction(scale.factor_num.into(), scale.factor_den),
        fraction(scale.offset_num.into(), scale.offset_den),
    ]
}
