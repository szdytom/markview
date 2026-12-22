//! Parsed declarations shared across resolved media environments.
use std::{
	collections::BTreeMap,
	ops::Deref,
	sync::{Arc, LazyLock, OnceLock},
};

use super::{
	ConditionSet, MediaContext, Rule, Stylesheet, StylesheetProperties,
};

type RuleLayer = Arc<[(ConditionSet, u32, Rule)]>;

/// Named sheets share declarations across media contexts. Loading one
/// theme need not parse the rest or build any unused rule indexes.
pub(super) struct NamedSheet {
	pub(super) source: Arc<StylesheetSource>,
	pub(super) resolved: OnceLock<Arc<Stylesheet>>,
}

pub(super) fn named(id: &str) -> Option<&'static NamedSheet> {
	macro_rules! sheets {
		($($name:literal),+ $(,)?) => {
			match id {
				$($name => {
					static SHEET: LazyLock<NamedSheet> = LazyLock::new(|| {
						let text = include_str!(concat!("../../styles/", $name, ".mvss.toml"));
						NamedSheet {
							source: Arc::new(StylesheetSource::parse(text).expect($name)),
							resolved: OnceLock::new(),
						}
					});
					Some(&*SHEET)
				},)+
				_ => None,
			}
		};
	}
	sheets!(
		"light",
		"dark",
		"celadon",
		"blueprint",
		"rosewood",
		"8-bit",
		"print",
		"monochrome",
		"qibaishi",
		"vangogh",
		"mondrian",
		"underlined-links",
		"hide-code-language",
		"caption-from-title",
		"right-align-list-numbers",
		"italic-emphasis",
		"booktabs",
		"right-align-equation-numbers",
	)
}

/// Validated stylesheet declarations before media selection and cascading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StylesheetSource {
	pub(super) properties: Arc<StylesheetProperties>,
	pub(super) layers: Vec<RuleLayer>,
	pub(super) has_media: bool,
}

impl Deref for StylesheetSource {
	type Target = StylesheetProperties;
	fn deref(&self) -> &Self::Target {
		&self.properties
	}
}

impl StylesheetSource {
	/// Shared declarations beneath every reader and export stylesheet.
	pub fn builtin() -> Arc<Self> {
		static BASE: OnceLock<Arc<StylesheetSource>> = OnceLock::new();
		BASE.get_or_init(|| {
			Arc::new(
				Self::parse(include_str!("../../styles/builtin.mvss.toml"))
					.expect("builtin stylesheet"),
			)
		})
		.clone()
	}

	/// Raw declarations only; merging these never reintroduces fallback fields.
	pub fn named_rules(id: &str) -> Option<Arc<Self>> {
		named(id).map(|entry| Arc::clone(&entry.source))
	}

	/// Merge declarations without selecting media or building a lookup index.
	pub fn merge(&mut self, higher: &Self) {
		Arc::make_mut(&mut self.properties).overlay(higher);
		self.layers.extend(higher.layers.iter().cloned());
		self.has_media |= higher.has_media;
	}
	/// The number of declarations, including currently inapplicable rules.
	pub fn rule_count(&self) -> usize {
		self.layers.iter().map(|layer| layer.len()).sum()
	}
	/// Select media, cascade layers and index only the effective rules.
	pub fn resolve(self: &Arc<Self>, media: MediaContext) -> Stylesheet {
		let mut sheet = Stylesheet {
			properties: self.properties.clone(),
			rules: self.resolve_rules(media),
			media,
			source: Some(self.clone()),
			..Stylesheet::default()
		};
		sheet.reindex();
		sheet
	}
	pub(super) fn resolve_rules(
		&self,
		media: MediaContext,
	) -> BTreeMap<ConditionSet, Rule> {
		let mut rules = BTreeMap::<ConditionSet, Rule>::new();
		for layer in &self.layers {
			for (conditions, mask, rule) in layer.iter() {
				if *mask == 0 || mask & media.0 != 0 {
					rules.entry(*conditions).or_default().overlay(rule);
				}
			}
		}
		rules
	}
	pub(super) fn from_resolved(sheet: &Stylesheet) -> Self {
		Self {
			properties: sheet.properties.clone(),
			layers: vec![
				sheet
					.rules
					.iter()
					.map(|(conditions, rule)| (*conditions, 0, rule.clone()))
					.collect(),
			],
			has_media: false,
		}
	}
}
