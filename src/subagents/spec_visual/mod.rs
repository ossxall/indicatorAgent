use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod workflow;
pub(crate) use workflow::generate;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VisualSpec {
    pub(crate) visualization: Vec<VisualPrimitiveSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VisualPrimitiveSpec {
    pub(crate) chart_id: String,
    pub(crate) chart_title: String,
    pub(crate) series_id: String,
    pub(crate) label: String,
    pub(crate) primitive: String,
    pub(crate) output: String,
    pub(crate) purpose: String,
}

pub(crate) fn validate(
    spec: &VisualSpec,
    indicator: &super::spec_indicator::IndicatorSpec,
) -> Result<()> {
    const SUPPORTED_PRIMITIVES: &[&str] = &[
        "candles",
        "bars",
        "line",
        "step",
        "dots",
        "area",
        "histogram",
        "band",
        "profile",
        "priceLine",
        "timeLine",
        "custom",
    ];

    if spec.visualization.is_empty() {
        bail!("the visual specification must declare at least one chart primitive");
    }

    let mut visual_ids = std::collections::HashSet::new();
    let mut chart_titles = std::collections::HashMap::new();
    for visual in &spec.visualization {
        if !SUPPORTED_PRIMITIVES.contains(&visual.primitive.as_str()) {
            bail!("unsupported open-charts primitive: {}", visual.primitive);
        }
        if visual.chart_id.trim().is_empty()
            || visual.chart_title.trim().is_empty()
            || visual.series_id.trim().is_empty()
            || visual.label.trim().is_empty()
            || visual.output.trim().is_empty()
            || visual.purpose.trim().is_empty()
        {
            bail!("each visual primitive must declare its chart, series, output, and purpose");
        }
        if visual.output != indicator.output.name {
            bail!(
                "visual output {} does not match the indicator output {}",
                visual.output,
                indicator.output.name
            );
        }
        if !visual_ids.insert((visual.chart_id.as_str(), visual.series_id.as_str())) {
            bail!(
                "series {} is duplicated in chart {}",
                visual.series_id,
                visual.chart_id
            );
        }
        if chart_titles
            .insert(visual.chart_id.as_str(), visual.chart_title.as_str())
            .is_some_and(|title| title != visual.chart_title)
        {
            bail!(
                "chart {} has conflicting titles in the visual specification",
                visual.chart_id
            );
        }
    }
    Ok(())
}

pub(crate) fn to_prompt_json(spec: &VisualSpec) -> Result<String> {
    serde_json::to_string_pretty(spec).context("could not serialize the visual specification")
}

pub(crate) fn json_schema() -> Result<String> {
    crate::subagents::schema::json_schema::<VisualSpec>()
        .context("could not generate the visual specification JSON Schema")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagents::spec_indicator::{
        IndicatorSpec, InputSpec, OutputSpec, ZodSchemas, expected_typescript_types,
    };

    fn indicator_spec() -> IndicatorSpec {
        IndicatorSpec {
            name: "Momentum".into(),
            summary: "Momentum value".into(),
            inputs: vec![InputSpec {
                field: "C".into(),
                description: "Close price series".into(),
            }],
            parameters: Vec::new(),
            zod_schemas: ZodSchemas {
                input: "z.object({ C: z.array(z.number().finite()).readonly() }).strict()".into(),
                options: "z.object({}).strict()".into(),
            },
            typescript_types: expected_typescript_types(),
            algorithm: vec!["Calculate momentum".into()],
            output: OutputSpec {
                name: "momentum".into(),
                output_type: "(number | null)[]".into(),
                alignment: "same_length_as_first_input".into(),
                warmup: "null until ready".into(),
            },
            edge_cases: vec!["empty input".into()],
            properties_to_test: Vec::new(),
        }
    }

    fn visual_spec() -> VisualSpec {
        VisualSpec {
            visualization: vec![VisualPrimitiveSpec {
                chart_id: "momentum".into(),
                chart_title: "Momentum".into(),
                series_id: "momentum-line".into(),
                label: "Momentum".into(),
                primitive: "line".into(),
                output: "momentum".into(),
                purpose: "Show calculated momentum".into(),
            }],
        }
    }

    #[test]
    fn validates_visuals_separately_against_the_indicator_output() {
        let indicator = indicator_spec();
        let mut visual = visual_spec();
        assert!(validate(&visual, &indicator).is_ok());

        visual.visualization[0].primitive = "volumeBars".into();
        assert!(validate(&visual, &indicator).is_err());
        visual.visualization[0].primitive = "line".into();

        visual.visualization[0].output = "other".into();
        assert!(validate(&visual, &indicator).is_err());
    }

    #[test]
    fn rejects_duplicate_series_and_empty_visual_specs() {
        let indicator = indicator_spec();
        let mut visual = visual_spec();
        visual.visualization.push(visual.visualization[0].clone());
        assert!(validate(&visual, &indicator).is_err());

        visual.visualization.clear();
        assert!(validate(&visual, &indicator).is_err());
    }
}
