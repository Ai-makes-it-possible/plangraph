//! Published chart shape and aggregation of its daily points.

use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct Dimensions {
    pub project: Option<String>,
    pub computer: Option<String>,
    pub model: Option<String>,
    pub label: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Point {
    pub at: i64,
    pub value: f64,
    pub samples: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct Series {
    #[serde(flatten)]
    pub dimensions: Dimensions,
    pub values: Vec<Point>,
}

#[derive(Serialize)]
pub(crate) struct Chart {
    id: &'static str,
    title: &'static str,
    unit: &'static str,
    source: &'static str,
    average: bool,
    pub missing: &'static str,
    /// The source that is missing, unreadable or out of date, shown in place of an empty chart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Seconds between rows when a chart is not daily.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<i64>,
    pub through: Option<i64>,
    pub series: Vec<Series>,
}

impl Chart {
    /// Name the measure and its coverage rule before adding observations.
    pub(crate) fn new(
        id: &'static str,
        title: &'static str,
        unit: &'static str,
        source: &'static str,
        average: bool,
        missing: &'static str,
    ) -> Self {
        Self {
            id,
            title,
            unit,
            source,
            average,
            missing,
            reason: None,
            step: None,
            through: None,
            series: Vec::new(),
        }
    }

    /// Add a fixed or aggregate coverage note without overwriting independent source diagnostics.
    pub(super) fn explain(&mut self, reason: &str) {
        if let Some(text) = &mut self.reason {
            if !text.contains(reason) {
                text.push(' ');
                text.push_str(reason);
            }
        } else {
            self.reason = Some(reason.to_owned());
        }
    }

    /// Keep one daily aggregate per set of dimensions, with its observation count.
    pub(crate) fn add(&mut self, dimensions: Dimensions, point: Point) {
        let index = self
            .series
            .iter()
            .position(|series| series.dimensions == dimensions);
        let series = if let Some(index) = index {
            &mut self.series[index]
        } else {
            self.series.push(Series {
                dimensions,
                values: Vec::new(),
            });
            self.series.last_mut().unwrap()
        };
        match series.values.binary_search_by_key(&point.at, |old| old.at) {
            Ok(index) => {
                let old = &mut series.values[index];
                let count = old.samples + point.samples;
                old.value = if self.average {
                    (old.value * old.samples as f64 + point.value * point.samples as f64)
                        / count as f64
                } else {
                    old.value + point.value
                };
                old.samples = count;
            }
            Err(index) => series.values.insert(index, point),
        }
    }
}
