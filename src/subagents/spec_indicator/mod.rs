use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

mod workflow;
pub(crate) use workflow::expand;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IndicatorSpec {
    pub(crate) name: String,
    pub(crate) summary: String,
    pub(crate) inputs: Vec<InputSpec>,
    #[serde(default)]
    pub(crate) parameters: Vec<ParameterSpec>,
    pub(crate) zod_schemas: ZodSchemas,
    pub(crate) typescript_types: TypeScriptTypes,
    #[serde(default = "default_visualization")]
    pub(crate) visualization: Vec<VisualPrimitiveSpec>,
    pub(crate) algorithm: Vec<String>,
    pub(crate) output: OutputSpec,
    pub(crate) edge_cases: Vec<String>,
    pub(crate) properties_to_test: Vec<TestProperty>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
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

pub(crate) fn default_visualization() -> Vec<VisualPrimitiveSpec> {
    vec![VisualPrimitiveSpec {
        chart_id: "indicator".to_owned(),
        chart_title: "Indicator".to_owned(),
        series_id: "output".to_owned(),
        label: "Output".to_owned(),
        primitive: "line".to_owned(),
        output: "output".to_owned(),
        purpose: "Show the primary numeric output as a line".to_owned(),
    }]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestProperty {
    pub(crate) description: String,
    pub(crate) code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ZodSchemas {
    pub(crate) input: String,
    pub(crate) options: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TypeScriptTypes {
    pub(crate) input: String,
    pub(crate) options: String,
    pub(crate) output: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InputSpec {
    pub(crate) field: String,
    pub(crate) description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ParameterSpec {
    pub(crate) name: String,
    #[serde(rename = "type")]
    pub(crate) parameter_type: String,
    pub(crate) description: String,
    pub(crate) default: f64,
    pub(crate) minimum: f64,
    pub(crate) maximum: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OutputSpec {
    pub(crate) name: String,
    #[serde(rename = "type")]
    pub(crate) output_type: String,
    pub(crate) alignment: String,
    pub(crate) warmup: String,
}

pub(crate) fn validate(spec: &IndicatorSpec) -> Result<()> {
    if !is_pascal_identifier(&spec.name) {
        bail!("name must be a valid PascalCase identifier");
    }
    if spec.summary.trim().is_empty() || spec.algorithm.is_empty() {
        bail!("the specification must describe the purpose and algorithm");
    }
    if spec.inputs.is_empty() {
        bail!("the indicator must use at least one O/H/L/C/V/T input");
    }
    let mut fields = std::collections::HashSet::new();
    for input in &spec.inputs {
        if !matches!(input.field.as_str(), "O" | "H" | "L" | "C" | "V" | "T") {
            bail!("unsupported input: {}", input.field);
        }
        if !fields.insert(input.field.as_str()) {
            bail!("input {} is duplicated", input.field);
        }
        if input.description.trim().is_empty() {
            bail!("each input must have a description");
        }
    }
    let supported_primitives = [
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
        bail!("the visual contract must declare at least one chart primitive");
    }
    let mut visual_ids = std::collections::HashSet::new();
    let mut chart_titles = std::collections::HashMap::new();
    for visual in &spec.visualization {
        if !supported_primitives.contains(&visual.primitive.as_str()) {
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
                "chart {} has conflicting titles in the visual contract",
                visual.chart_id
            );
        }
    }
    if spec.output.output_type != "(number | null)[]"
        || spec.output.alignment != "same_length_as_first_input"
        || spec.output.name.trim().is_empty()
        || spec.output.warmup.trim().is_empty()
    {
        bail!("the output must be a series aligned with the first input");
    }
    if spec.properties_to_test.len() != 3 {
        bail!("exactly three test properties are required");
    }
    for property in &spec.properties_to_test {
        let code = property.code.trim();
        if property.description.trim().is_empty()
            || !code.starts_with("fc.property(")
            || !code.ends_with(')')
            || code.matches("fc.property").count() != 1
            || code.contains("fc.assert")
            || code.chars().count() > 10_000
        {
            bail!(
                "each property must include a description and a valid fc.property(...) expression"
            );
        }
    }
    let mut parameter_names = std::collections::HashSet::new();
    for parameter in &spec.parameters {
        if !is_identifier(&parameter.name)
            || !parameter_names.insert(parameter.name.as_str())
            || !parameter.default.is_finite()
            || !parameter.minimum.is_finite()
            || !parameter.maximum.is_finite()
            || !matches!(parameter.parameter_type.as_str(), "integer" | "number")
            || (parameter.parameter_type == "integer"
                && (parameter.default.fract() != 0.0
                    || parameter.minimum.fract() != 0.0
                    || parameter.maximum.fract() != 0.0))
            || parameter.minimum > parameter.maximum
            || !(parameter.minimum..=parameter.maximum).contains(&parameter.default)
        {
            bail!("invalid parameter: {}", parameter.name);
        }
    }
    let expected_schemas = expected_zod_schemas(spec);
    if compact_code(&spec.zod_schemas.input) != compact_code(&expected_schemas.input) {
        bail!("zod_schemas.input must validate exactly the declared inputs");
    }
    if compact_code(&spec.zod_schemas.options) != compact_code(&expected_schemas.options) {
        bail!("zod_schemas.options must validate exactly the declared parameters");
    }
    let expected_types = expected_typescript_types();
    if compact_code(&spec.typescript_types.input) != compact_code(&expected_types.input)
        || compact_code(&spec.typescript_types.options) != compact_code(&expected_types.options)
        || compact_code(&spec.typescript_types.output) != compact_code(&expected_types.output)
    {
        bail!("typescript_types must match the types inferred by Zod and the output");
    }
    Ok(())
}

pub(crate) fn expected_zod_schemas(spec: &IndicatorSpec) -> ZodSchemas {
    let inputs = spec
        .inputs
        .iter()
        .map(|input| format!("{}: z.array(z.number().finite()).readonly()", input.field))
        .collect::<Vec<_>>()
        .join(", ");
    let parameters = spec
        .parameters
        .iter()
        .map(|parameter| {
            let integer = if parameter.parameter_type == "integer" {
                ".int()"
            } else {
                ""
            };
            format!(
                "{}: z.number().finite(){}.min({}).max({}).default({})",
                parameter.name, integer, parameter.minimum, parameter.maximum, parameter.default
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    ZodSchemas {
        input: object_schema(&inputs),
        options: object_schema(&parameters),
    }
}

pub(crate) fn expected_typescript_types() -> TypeScriptTypes {
    TypeScriptTypes {
        input: "z.input<typeof IndicatorInputSchema>".to_owned(),
        options: "z.input<typeof IndicatorOptionsSchema>".to_owned(),
        output: "(number | null)[]".to_owned(),
    }
}

fn object_schema(fields: &str) -> String {
    if fields.is_empty() {
        "z.object({}).strict()".to_owned()
    } else {
        format!("z.object({{ {fields} }}).strict()")
    }
}

fn compact_code(code: &str) -> String {
    code.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

pub(crate) fn to_prompt_json(spec: &IndicatorSpec) -> Result<String> {
    serde_json::to_string_pretty(spec).context("could not serialize the specification")
}

fn is_pascal_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_uppercase())
        && chars.all(|ch| ch.is_ascii_alphanumeric())
}

fn is_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example_spec() -> IndicatorSpec {
        IndicatorSpec {
            name: "SimpleAverage".into(),
            summary: "Average close".into(),
            inputs: vec![InputSpec {
                field: "C".into(),
                description: "Close price series".into(),
            }],
            parameters: vec![ParameterSpec {
                name: "period".into(),
                parameter_type: "integer".into(),
                description: "Window".into(),
                default: 3.0,
                minimum: 1.0,
                maximum: 100.0,
            }],
            zod_schemas: ZodSchemas {
                input: "z.object({ C: z.array(z.number().finite()).readonly() }).strict()".into(),
                options: "z.object({ period: z.number().finite().int().min(1).max(100).default(3) }).strict()".into(),
            },
            typescript_types: expected_typescript_types(),
            visualization: default_visualization(),
            algorithm: vec!["Calculate the moving average".into()],
            output: OutputSpec {
                name: "average".into(),
                output_type: "(number | null)[]".into(),
                alignment: "same_length_as_first_input".into(),
                warmup: "null until ready".into(),
            },
            edge_cases: vec!["empty input".into()],
            properties_to_test: vec![
                TestProperty {
                    description: "length matches input".into(),
                    code: "fc.property(fc.array(fc.integer()), (C) => calculate({ C }).length === C.length)".into(),
                },
                TestProperty {
                    description: "finite output".into(),
                    code: "fc.property(fc.array(fc.integer()), (C) => calculate({ C }).every((value) => value === null || Number.isFinite(value)))".into(),
                },
                TestProperty {
                    description: "constant input yields same average".into(),
                    code: "fc.property(fc.integer(), (value) => calculate({ C: Array(20).fill(value) }).every((result) => result === null || result === value))".into(),
                },
            ],
        }
    }

    #[test]
    fn accepts_supported_series_and_contract() {
        assert!(validate(&example_spec()).is_ok());
    }

    #[test]
    fn rejects_zod_schemas_that_do_not_match_the_contract() {
        let mut spec = example_spec();
        spec.zod_schemas.options = "z.object({ period: z.number() })".into();
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn rejects_typescript_types_that_do_not_match_zod_inference() {
        let mut spec = example_spec();
        spec.typescript_types.input = "Record<string, unknown>".into();
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn generates_empty_options_schema_without_parameters() {
        let mut spec = example_spec();
        spec.parameters.clear();
        spec.zod_schemas = expected_zod_schemas(&spec);
        assert_eq!(spec.zod_schemas.options, "z.object({}).strict()");
        assert!(validate(&spec).is_ok());
    }

    #[test]
    fn requires_exactly_three_test_properties() {
        let mut spec = example_spec();
        spec.properties_to_test.push(TestProperty {
            description: "another invariant".into(),
            code: "fc.property(fc.constant(true), (value) => value)".into(),
        });
        assert!(validate(&spec).is_err());
        spec.properties_to_test.pop();
        spec.properties_to_test.pop();
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn rejects_test_properties_that_are_only_descriptions() {
        let mut spec = example_spec();
        spec.properties_to_test[0].code = "length matches input".into();
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn rejects_unsupported_market_fields() {
        let mut spec = example_spec();
        spec.inputs[0].field = "AdjClose".into();
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn validates_visual_primitives_against_the_open_charts_generator_api() {
        let mut spec = example_spec();
        assert!(validate(&spec).is_ok());

        spec.visualization[0].primitive = "volumeBars".into();
        assert!(validate(&spec).is_err());

        spec.visualization[0].primitive = "histogram".into();
        let duplicate = spec.visualization[0].clone();
        spec.visualization.push(duplicate);
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn legacy_specs_receive_a_default_line_visualization() {
        let mut serialized = serde_json::to_value(example_spec()).unwrap();
        serialized.as_object_mut().unwrap().remove("visualization");

        let spec: IndicatorSpec = serde_json::from_value(serialized).unwrap();
        assert_eq!(spec.visualization[0].primitive, "line");
        assert!(validate(&spec).is_ok());
    }

    #[test]
    fn rejects_invalid_parameter_bounds() {
        let mut spec = example_spec();
        spec.parameters[0].default = 101.0;
        assert!(validate(&spec).is_err());
    }

    #[test]
    fn rejects_fractional_integer_parameters() {
        let mut spec = example_spec();
        spec.parameters[0].default = 1.5;
        assert!(validate(&spec).is_err());
    }
}
