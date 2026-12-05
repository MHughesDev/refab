//! Where the Assistant's tools come from: the one tool layer
//! (`crate::tools`, ADR-0021). The Assistant reads only
//! [`crate::tools::registry`] and calls only [`crate::tools::call`]; it
//! defines no tool and decides nothing from a result (ADR-0012).
//!
//! [`ToolSource`] lets tests put a fake registry behind the same types;
//! [`ToolLayer`] is the real one.

use async_trait::async_trait;
use refab_protocol::AgentId;
use serde_json::Value;

use super::model::ModelTool;
use crate::state::AppState;
use crate::tools::{ToolDef, ToolError, ToolOutput};

/// A tool registry and its dispatcher.
#[async_trait]
pub trait ToolSource: Send + Sync + 'static {
    /// Every tool, in registry order.
    fn definitions(&self) -> Vec<ToolDef>;

    /// Run `name` for `agent` under its grant.
    async fn call(
        &self,
        app: &AppState,
        agent: &AgentId,
        name: &str,
        input: Value,
    ) -> Result<ToolOutput, ToolError>;
}

/// The real tool layer.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolLayer;

#[async_trait]
impl ToolSource for ToolLayer {
    fn definitions(&self) -> Vec<ToolDef> {
        crate::tools::registry().to_vec()
    }

    async fn call(
        &self,
        app: &AppState,
        agent: &AgentId,
        name: &str,
        input: Value,
    ) -> Result<ToolOutput, ToolError> {
        crate::tools::call(app, agent, name, input).await
    }
}

/// The tools as the model is given them: each definition's name,
/// description and input schema, in order, and nothing else.
pub fn model_tools(defs: &[ToolDef]) -> Vec<ModelTool> {
    defs.iter()
        .map(|d| ModelTool {
            name: d.name.to_owned(),
            description: d.description.to_owned(),
            input_schema: d.input_schema.clone(),
        })
        .collect()
}
