use crate::{api::ConversationMessage, tools::indicator_catalog};

pub(super) fn catalog_context(
    prompt: &str,
    conversation_context: &[ConversationMessage],
) -> String {
    let mut lookup_text = prompt.to_owned();
    for message in conversation_context {
        if message.role == crate::api::MessageRole::User {
            lookup_text.push('\n');
            lookup_text.push_str(&message.content);
        }
    }

    let matches = indicator_catalog::find_in_text(&lookup_text);
    if matches.is_empty() {
        return "Local indicator catalog lookup: no exact catalog entry matched. \
                This does not prove that the name is not an indicator; do not \
                invent a definition or defaults."
            .to_owned();
    }

    let mut context = String::from(
        "Local indicator catalog lookup (read-only reference; use only if relevant \
         to the user's creation request):",
    );
    for entry in matches {
        context.push_str(&format!(
            "\n- Name: {}\n  Aliases: {}\n  Category: {}\n  Definition: {}\n  Formula: {}\n  Conventional defaults: {}\n  Reference: {}",
            entry.name,
            entry.aliases.join(", "),
            entry.category,
            entry.definition,
            entry.formula,
            entry.standard_defaults,
            entry.reference
        ));
    }
    context
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_context_includes_defaults_for_a_recognized_indicator() {
        let context = catalog_context("Create an RSI 14 indicator.", &[]);
        assert!(context.contains("Relative Strength Index"));
        assert!(context.contains("period=14"));
        assert!(context.contains("Wilder"));
    }

    #[test]
    fn catalog_context_does_not_infer_defaults_for_unknown_names() {
        let context = catalog_context("Create a custom trend oscillator.", &[]);
        assert!(context.contains("no exact catalog entry matched"));
        assert!(context.contains("do not invent"));
    }
}
