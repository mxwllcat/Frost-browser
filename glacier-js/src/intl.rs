//! Locale-sensitive string comparison. Keep the ICU tables shared in
//! read-only memory and bind each comparator to its own resolved options.
use super::*;
use icu_collator::{
    options::{AlternateHandling, CaseLevel, CollatorOptions, Strength},
    preferences::{CollationCaseFirst, CollationNumericOrdering, CollationType},
    Collator, CollatorBorrowed, CollatorPreferences,
};
use icu_locale_core::Locale;

pub(super) struct Comparison {
    engine: CollatorBorrowed<'static>,
    locale: String,
    usage: String,
}

impl<'a, H: Host> Vm<'a, H> {
    pub(super) fn format_decimal(&mut self, n: f64, args: &[Value]) -> Result<Value> {
        use fixed_decimal::{Decimal, SignedRoundingMode, UnsignedRoundingMode};
        use icu_decimal::{
            options::{DecimalFormatterOptions, GroupingStrategy},
            DecimalFormatter,
        };
        let locales = self.locale_list(args.first().unwrap_or(&Undefined))?;
        let locale = locales
            .into_iter()
            .next()
            .unwrap_or_else(|| "ru-RU".parse().unwrap());
        let mut settings = DecimalFormatterOptions::default();
        let mut percent = false;
        let mut min = 0;
        let mut max = 3;
        let config = args.get(1).cloned().unwrap_or(Undefined);
        if config == Null {
            return self.raise("TypeError", "missing number options");
        }
        if matches!(config, Object(_) | Host(_)) {
            let style = self.get_js(config.clone(), "style")?;
            if style != Undefined {
                match self.as_string(style)?.as_str() {
                    "percent" => percent = true,
                    "decimal" => (),
                    "currency" | "unit" => return Err("unsupported numeric style".into()),
                    _ => return self.raise("RangeError", "invalid numeric style"),
                }
            }
            let mut digits = |key: &str, fallback: i16| -> Result<i16> {
                let value = self.get_js(config.clone(), key)?;
                if value == Undefined {
                    return Ok(fallback);
                }
                let count = self.primitive(value)?.number()?;
                if !(0.0..=100.0).contains(&count) {
                    return self.raise("RangeError", "invalid fraction digit count");
                }
                Ok(count as i16)
            };
            min = digits("minimumFractionDigits", 0)?;
            max = digits(
                "maximumFractionDigits",
                if percent { min } else { min.max(3) },
            )?;
            if max < min {
                return self.raise("RangeError", "invalid fraction digit range");
            }
            let grouping = self.get_js(config, "useGrouping")?;
            if grouping != Undefined && !grouping.truth() {
                settings.grouping_strategy = Some(GroupingStrategy::Never)
            }
        }
        if n.is_nan() {
            return Ok(Text("NaN".into()));
        }
        if n.is_infinite() {
            return Ok(Text(if n.is_sign_negative() { "-∞" } else { "∞" }.into()));
        }
        let mut value = n
            .to_string()
            .parse::<Decimal>()
            .map_err(|_| "invalid decimal")?;
        if percent {
            value.multiply_pow10(2)
        }
        value.round_with_mode(
            -max,
            SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand),
        );
        value.trim_start();
        value.trim_end();
        value.pad_end(-min);
        let language = locale.id.language;
        let formatter = DecimalFormatter::try_new(locale.into(), settings)
            .map_err(|_| "missing decimal data")?;
        let mut out = formatter.format(&value).to_string();
        if percent {
            match language.as_str() {
                "ru" | "de" | "fr" | "sv" | "fi" | "cs" | "es" | "uk" | "nb" => {
                    out.push_str("\u{a0}%")
                }
                "tr" => out.insert(0, '%'),
                _ => out.push('%'),
            }
        }
        Ok(Text(out))
    }

    fn locale_list(&mut self, source: &Value) -> Result<Vec<Locale>> {
        let mut out = vec![];
        let names = match source {
            Undefined => vec![],
            Text(_) | Units(_) => vec![source.clone()],
            Null => return self.raise("TypeError", "missing locale list"),
            Object(_) | Host(_) => self.iterable_values(source, true, &Undefined)?,
            _ => vec![],
        };
        for name in names {
            if !matches!(name, Text(_) | Units(_) | Object(_) | Host(_)) {
                return self.raise("TypeError", "invalid locale");
            }
            let s = self.as_string(name)?;
            let Ok(locale) = Locale::try_from_str(&s) else {
                return self.raise("RangeError", "invalid language tag");
            };
            if !out.contains(&locale) {
                out.push(locale)
            }
        }
        Ok(out)
    }
    fn collation(&mut self, args: &[Value]) -> Result<Comparison> {
        let mut locales = self.locale_list(args.first().unwrap_or(&Undefined))?;
        let locale = if locales.is_empty() {
            "ru-RU".parse::<Locale>().unwrap()
        } else {
            locales.swap_remove(0)
        };
        let mut prefs = CollatorPreferences::from(locale.clone());
        let mut opts = CollatorOptions::default();
        let options = args.get(1).cloned().unwrap_or(Undefined);
        if options == Null {
            return self.raise("TypeError", "invalid collator options");
        }
        let mut usage = String::from("sort");
        if matches!(options, Object(_) | Host(_)) {
            let mut choice = |key: &str, default: &str, allowed: &[&str]| -> Result<String> {
                let value = self.get_js(options.clone(), key)?;
                if value == Undefined {
                    return Ok(default.into());
                }
                let name = self.as_string(value)?;
                if !allowed.contains(&name.as_str()) {
                    return self.raise("RangeError", "invalid collation option");
                }
                Ok(name)
            };
            usage = choice("usage", "sort", &["sort", "search"])?;
            if usage == "search" {
                prefs.collation_type = Some(CollationType::Search)
            }
            let first = choice("caseFirst", "", &["upper", "lower", "false"])?;
            prefs.case_first = match first.as_str() {
                "upper" => Some(CollationCaseFirst::Upper),
                "lower" => Some(CollationCaseFirst::Lower),
                "false" => Some(CollationCaseFirst::False),
                _ => prefs.case_first,
            };
            let sensitivity = choice(
                "sensitivity",
                "variant",
                &["base", "accent", "case", "variant"],
            )?;
            opts.strength = Some(match sensitivity.as_str() {
                "case" => {
                    opts.case_level = Some(CaseLevel::On);
                    Strength::Primary
                }
                "base" => Strength::Primary,
                "accent" => Strength::Secondary,
                _ => Strength::Tertiary,
            });
            let numeric = self.get_js(options.clone(), "numeric")?;
            if numeric != Undefined {
                prefs.numeric_ordering = Some(if numeric.truth() {
                    CollationNumericOrdering::True
                } else {
                    CollationNumericOrdering::False
                })
            }
            let ignore = self.get_js(options, "ignorePunctuation")?;
            if ignore != Undefined {
                opts.alternate_handling = Some(if ignore.truth() {
                    AlternateHandling::Shifted
                } else {
                    AlternateHandling::NonIgnorable
                })
            }
        }
        let engine = Collator::try_new(prefs, opts).map_err(|_| "missing locale data")?;
        Ok(Comparison {
            engine,
            locale: locale.id.to_string(),
            usage,
        })
    }

    pub(super) fn intl_call(
        &mut self,
        op: &str,
        args: Vec<Value>,
        receiver: Value,
    ) -> Result<Value> {
        if op == "canonical" {
            let tags = self.locale_list(args.first().unwrap_or(&Undefined))?;
            return Ok(self.list_value(
                tags.into_iter()
                    .map(|locale| Text(locale.to_string()))
                    .collect(),
            ));
        }
        if op == "Collator" {
            if self.collators.len() >= 1024 {
                return Err("collator limit".into());
            }
            let comparison = self.collation(&args)?;
            let object = self.object(ObjectData::default());
            let Object(id) = object else { unreachable!() };
            self.collators.insert(id, comparison);
            let compare = self.call(
                Builtin("bind"),
                vec![object.clone()],
                Builtin("Intl.compare"),
            )?;
            self.objects[id].fields.insert("compare".into(), compare);
            self.objects[id]
                .fields
                .insert("resolvedOptions".into(), Builtin("Intl.resolvedOptions"));
            return Ok(object);
        }
        let Object(id) = receiver else {
            return self.raise("TypeError", "invalid collator");
        };
        if !self.collators.contains_key(&id) {
            return self.raise("TypeError", "invalid collator");
        }
        if op == "compare" {
            let a = self.as_string(args.first().cloned().unwrap_or(Undefined))?;
            let b = self.as_string(args.get(1).cloned().unwrap_or(Undefined))?;
            return Ok(Number(
                self.collators[&id].engine.compare(&a, &b) as i8 as f64
            ));
        }
        let collator = &self.collators[&id];
        let resolved = collator.engine.resolved_options();
        let sensitivity = match resolved.strength {
            Strength::Primary if resolved.case_level == CaseLevel::On => "case",
            Strength::Primary => "base",
            Strength::Secondary => "accent",
            _ => "variant",
        };
        let first = match resolved.case_first {
            CollationCaseFirst::Lower => "lower",
            CollationCaseFirst::Upper => "upper",
            _ => "false",
        };
        Ok(self.object(ObjectData {
            fields: IndexMap::from([
                ("locale".into(), Text(collator.locale.clone())),
                ("usage".into(), Text(collator.usage.clone())),
                (
                    "numeric".into(),
                    Bool(resolved.numeric == CollationNumericOrdering::True),
                ),
                ("caseFirst".into(), Text(first.into())),
                ("sensitivity".into(), Text(sensitivity.into())),
                (
                    "ignorePunctuation".into(),
                    Bool(resolved.alternate_handling == AlternateHandling::Shifted),
                ),
            ]),
            ..Default::default()
        }))
    }
}
