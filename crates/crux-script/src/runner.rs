//! Validation, execution, replay, and control-flow interpretation for pipelines.

/// Pipeline runner — interprets a parsed YAML pipeline against CruxCtx + HandlerRegistry.
use std::sync::{Arc, Mutex};

use crux_runtime::prelude::*;
use crux_schema::crux_value::Crux;
use crux_types::budget::{Budget, HandlerUsage, UsdAmount};
use crux_types::error::CruxErr;
use serde_json::Value;

use crate::Metering;
use crate::expr::{ExprContext, ExprError, StepResult};
use crate::ir::{
    RuntimeScopes, TypedHandlerStep, TypedPipeline, TypedRecoveryStep, TypedStep, TypedStepKind,
};
use crate::registry::HandlerRegistry;
use crate::schema::{
    BudgetDef, DEFAULT_MAX_CONCURRENCY, DelegateNode, ExpectDef, ForEachNode, JoinAllNode,
    PipeNode, PipelineDef, RouteNode, SpeculateMode, SpeculateNode,
};

/// Executes parsed pipelines against a handler registry.
pub struct Runner {
    registry: Arc<HandlerRegistry>,
}

impl Runner {
    /// Creates a runner backed by a shared handler and agent registry.
    pub fn new(registry: Arc<HandlerRegistry>) -> Self {
        Self { registry }
    }

    /// Run a pipeline definition with the given input, producing a full Crux trace.
    ///
    /// Validates the pipeline against the handler registry before execution.
    /// If validation produces any errors, returns immediately with a failed trace.
    /// Warnings are printed to stderr.
    pub async fn run(&self, pipeline: &PipelineDef, input: Value) -> Crux<Value> {
        let compilation = crate::compile_pipeline(
            pipeline,
            &self.registry,
            crate::CompileOptions::permissive(),
        );
        for diagnostic in compilation.diagnostics() {
            if diagnostic.severity == crate::validator::DiagnosticSeverity::Warning
                && diagnostic.code != crate::ValidationCode::MissingContract
            {
                eprintln!(
                    "[crux] warning: {}: {}",
                    diagnostic.location, diagnostic.message
                );
            }
        }
        let diagnostics = compilation.diagnostics().to_vec();
        match compilation.into_artifact() {
            Some(compiled) => self.run_compiled(&compiled, input).await,
            None => compilation_failure(&pipeline.pipeline, &diagnostics),
        }
    }

    /// Execute a pipeline whose handlers were resolved during compilation.
    pub async fn run_compiled(&self, pipeline: &TypedPipeline, input: Value) -> Crux<Value> {
        self.run_compiled_core(pipeline, input, None, ReplayMode::Strict, None)
            .await
    }

    /// Execute a compiled pipeline through one named top-level step.
    ///
    /// The boundary step is included. Nested control-flow nodes remain atomic.
    pub async fn run_compiled_through(
        &self,
        pipeline: &TypedPipeline,
        input: Value,
        through: &str,
    ) -> Crux<Value> {
        self.run_compiled_core(pipeline, input, None, ReplayMode::Strict, Some(through))
            .await
    }

    /// Execute a compiled pipeline using values cached in a previous trace.
    ///
    /// Typed pipelines that read handler-reported confidence cannot be replayed
    /// because replay traces currently retain handler values but not confidence.
    pub async fn run_compiled_with_replay(
        &self,
        pipeline: &TypedPipeline,
        input: Value,
        previous: &Crux<Value>,
        mode: ReplayMode,
    ) -> Crux<Value> {
        self.run_compiled_core(pipeline, input, Some(previous), mode, None)
            .await
    }

    /// Execute a compiled pipeline through one named top-level step using replayed values.
    pub async fn run_compiled_through_with_replay(
        &self,
        pipeline: &TypedPipeline,
        input: Value,
        previous: &Crux<Value>,
        mode: ReplayMode,
        through: &str,
    ) -> Crux<Value> {
        self.run_compiled_core(pipeline, input, Some(previous), mode, Some(through))
            .await
    }

    async fn run_compiled_core(
        &self,
        pipeline: &TypedPipeline,
        input: Value,
        previous: Option<&Crux<Value>>,
        mode: ReplayMode,
        through: Option<&str>,
    ) -> Crux<Value> {
        let mut ctx = CruxCtx::new(&pipeline.name);
        let steps = match through {
            Some(boundary) => {
                let Some(index) = pipeline.steps.iter().position(|step| step.name == boundary)
                else {
                    return ctx.finalize(Err(CruxErr::step_failed(
                        &pipeline.name,
                        format!("unknown top-level step boundary '{boundary}'"),
                    )));
                };
                &pipeline.steps[..=index]
            }
            None => pipeline.steps.as_slice(),
        };
        let replay_version =
            crux_runtime::recorder::hash_content(&(pipeline.definition_fingerprint, &input));
        ctx.set_pipeline_version(format!("compiled-{replay_version:016x}"));
        if previous.is_some() && pipeline.prefix_is_confidence_dependent(steps.len()) {
            return ctx.finalize(Err(CruxErr::step_failed(
                &pipeline.name,
                "confidence-dependent typed pipelines cannot be replayed",
            )));
        }
        if let Some(schema) = &pipeline.input_schema
            && let Err(violation) = schema.validate(&input)
        {
            return ctx.finalize(Err(CruxErr::step_failed(
                &pipeline.name,
                format!("pipeline input contract violated: {violation}"),
            )));
        }
        if let Some(budget_def) = &pipeline.budget {
            match budget_from_def(budget_def) {
                Ok(budget) => ctx.set_budget(budget),
                Err(error) => return ctx.finalize(Err(error)),
            }
        }
        if let Some(previous) = previous {
            ctx.set_replay_mode(mode);
            ctx.replay_from(previous);
        }

        let mut expr_ctx = ExprContext::new(input.clone());
        let mut scopes = RuntimeScopes::default();
        let mut variables = pipeline.variables.iter().collect::<Vec<_>>();
        variables.sort_by_key(|(_, binding)| binding.id.0);
        for (name, binding) in variables {
            match binding.value.evaluate(&expr_ctx) {
                Ok(value) => {
                    expr_ctx.vars.insert(name.clone(), value);
                }
                Err(error) => {
                    return ctx.finalize(Err(CruxErr::step_failed(name, error.to_string())));
                }
            }
        }

        let result = self
            .execute_typed_steps(&mut ctx, steps, input, &mut expr_ctx, &mut scopes)
            .await;
        ctx.finalize(result)
    }

    async fn execute_typed_handler_step(
        &self,
        ctx: &mut CruxCtx,
        handler: &TypedHandlerStep,
        current_input: &Value,
        expr_ctx: &mut ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let args = handler
            .args
            .as_ref()
            .map(|args| args.evaluate_scoped(expr_ctx, scopes))
            .transpose()
            .map_err(|error| CruxErr::step_failed(&handler.node.step, error.to_string()))?
            .unwrap_or(Value::Null);
        let invocation = crate::StepInvocation::new(current_input.clone(), args);
        let (max_attempts, delay_ms) = match &handler.node.retry {
            Some(retry) => (retry.count + 1, retry.delay_ms),
            None => (1, 0),
        };

        let mut last_error = None;
        let mut success = None;
        for attempt in 0..max_attempts {
            let label = if handler.node.retry.is_some() {
                format!("{}::attempt{}", handler.node.step, attempt + 1)
            } else {
                handler.node.step.clone()
            };
            match run_typed_step_once(
                ctx,
                &label,
                Arc::clone(&handler.runner),
                invocation.clone(),
                handler.node.timeout_ms,
            )
            .await
            {
                Ok(output) => {
                    success = Some(output);
                    break;
                }
                Err(error) => {
                    last_error = Some(error);
                    if attempt + 1 < max_attempts && delay_ms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                }
            }
        }

        let (output, confidence) = match success {
            Some(output) => output,
            None => {
                let error = last_error.expect("a failed attempt records an error");
                if let Some(recovery) = &handler.recovery {
                    match self
                        .execute_typed_recovery(
                            ctx,
                            &handler.node.step,
                            recovery,
                            current_input,
                            expr_ctx,
                            scopes,
                        )
                        .await
                    {
                        Ok(value) => (value, None),
                        Err(recovery_error) if handler.node.allow_failure => {
                            (failed_allowed_value(&recovery_error), None)
                        }
                        Err(recovery_error) => return Err(recovery_error),
                    }
                } else if handler.node.allow_failure {
                    (failed_allowed_value(&error), None)
                } else {
                    return Err(error);
                }
            }
        };

        if let Some(expect) = &handler.node.expect {
            check_expect(&handler.node.step, &output, expect)?;
        }
        expr_ctx.steps.insert(
            handler.node.step.clone(),
            StepResult::scalar(output.clone(), confidence),
        );
        Ok(output)
    }

    async fn execute_typed_recovery(
        &self,
        ctx: &mut CruxCtx,
        step_name: &str,
        recovery: &TypedRecoveryStep,
        current_input: &Value,
        expr_ctx: &ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let args = recovery
            .args
            .as_ref()
            .map(|args| args.evaluate_scoped(expr_ctx, scopes))
            .transpose()
            .map_err(|error| CruxErr::step_failed(step_name, error.to_string()))?
            .unwrap_or(Value::Null);
        let label = format!("{step_name}::on_error");
        run_typed_step_once(
            ctx,
            &label,
            Arc::clone(&recovery.runner),
            crate::StepInvocation::new(current_input.clone(), args),
            None,
        )
        .await
        .map(|(value, _)| value)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_pipe(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        node: &PipeNode,
        stages: &[crate::ir::TypedArm],
        current: Value,
        expr_ctx: &mut ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let mut output = current;
        let mut confidence = None;
        for stage in stages {
            let args = evaluate_typed_args(stage.args.as_ref(), expr_ctx, scopes, &step.name)?;
            let step_label = format!("{}::{}", node.pipe, stage.node.label());
            let invocation = crate::StepInvocation::new(output, args);
            match run_typed_step_once(
                ctx,
                &step_label,
                Arc::clone(&stage.runner),
                invocation,
                None,
            )
            .await
            {
                Ok((value, stage_confidence)) => {
                    output = value;
                    confidence = stage_confidence;
                }
                Err(error @ CruxErr::StepFailed { .. }) if stage.node.allow_failure() => {
                    output = failed_allowed_value(&error);
                    confidence = None;
                }
                Err(error) => return Err(error),
            }
        }
        record_typed_result(expr_ctx, &step.name, &output, confidence);
        Ok(output)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_join(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        node: &JoinAllNode,
        arms: &[crate::ir::TypedArm],
        current: &Value,
        expr_ctx: &mut ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let confidence_cells = typed_confidence_cells(arms.len());
        let usage_cells = typed_usage_cells(arms.len());
        let mut runtime_arms = Vec::with_capacity(arms.len());
        for ((arm, confidence), usage) in arms
            .iter()
            .zip(confidence_cells.iter())
            .zip(usage_cells.iter())
        {
            let args = evaluate_typed_args(arm.args.as_ref(), expr_ctx, scopes, &step.name)?;
            let runner = Arc::clone(&arm.runner);
            let label = arm.node.label();
            let step_label = format!("{}::{label}", node.join_all);
            let confidence = Arc::clone(confidence);
            let usage = Arc::clone(usage);
            let input = current.clone();
            let allow_failure = arm.node.allow_failure();
            let future: BoxFut<Value> = Box::pin(async move {
                match run_typed_runner_direct(
                    step_label,
                    runner,
                    crate::StepInvocation::new(input, args),
                    confidence,
                    usage,
                )
                .await
                {
                    Err(error) if allow_failure => Ok(failed_allowed_value(&error)),
                    result => result,
                }
            });
            runtime_arms.push((label, future));
        }
        let results = ctx.join_all(&node.join_all, runtime_arms).await;
        record_usage_cells(
            ctx,
            arms.iter().map(|arm| arm.node.label()),
            &usage_cells,
            results.as_ref().err(),
        )?;
        let output = Value::Array(results?);
        let scores = confidence_cells
            .iter()
            .filter_map(typed_confidence)
            .collect::<Vec<_>>();
        let confidence =
            (!scores.is_empty()).then(|| scores.iter().sum::<f32>() / scores.len() as f32);
        // Expose each arm under the group name so `steps.<group>.<arm>.output`
        // stays addressable.
        let members = arms
            .iter()
            .map(|arm| arm.node.label())
            .zip(output.as_array().into_iter().flatten())
            .map(|(label, value)| (label.to_string(), value.clone()))
            .collect();
        expr_ctx.steps.insert(
            step.name.clone(),
            StepResult {
                output: output.clone(),
                confidence,
                members,
            },
        );
        Ok(output)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_route(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        node: &RouteNode,
        value: &crate::ir::TypedValue,
        branches: &[crate::ir::TypedRouteBranch],
        current: &Value,
        expr_ctx: &mut ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let routing_confidence = value
            .evaluate_scoped(expr_ctx, scopes)
            .map_err(|error| CruxErr::step_failed(&step.name, error.to_string()))?
            .as_f64()
            .map(|value| value as f32)
            .ok_or_else(|| CruxErr::step_failed(&step.name, ExprError::NotNumeric.to_string()))?;
        let confidence_cells = typed_confidence_cells(branches.len());
        let usage_cells = typed_usage_cells(branches.len());
        let mut routes = Vec::with_capacity(branches.len());
        for ((branch, confidence), usage) in branches
            .iter()
            .zip(confidence_cells.iter())
            .zip(usage_cells.iter())
        {
            let args = evaluate_typed_args(branch.args.as_ref(), expr_ctx, scopes, &step.name)?;
            let runner = Arc::clone(&branch.runner);
            let step_label = format!("{}::{}", node.route_on_confidence, branch.node.label);
            let confidence = Arc::clone(confidence);
            let usage = Arc::clone(usage);
            let input = current.clone();
            routes.push((
                parse_range(&branch.node.range),
                branch.node.label.as_str(),
                Box::pin(run_typed_runner_direct(
                    step_label,
                    runner,
                    crate::StepInvocation::new(input, args),
                    confidence,
                    usage,
                )) as BoxFut<Value>,
            ));
        }
        let output = ctx
            .route_on_confidence(&node.route_on_confidence, routing_confidence, routes)
            .await;
        record_usage_cells(
            ctx,
            branches.iter().map(|branch| branch.node.label.as_str()),
            &usage_cells,
            output.as_ref().err(),
        )?;
        let output = output?;
        let confidence = confidence_cells
            .iter()
            .find_map(typed_confidence)
            .or(Some(routing_confidence));
        record_typed_result(expr_ctx, &step.name, &output, confidence);
        Ok(output)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_speculation(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        node: &SpeculateNode,
        arms: &[crate::ir::TypedArm],
        current: &Value,
        expr_ctx: &mut ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let confidence_cells = typed_confidence_cells(arms.len());
        let usage_cells = typed_usage_cells(arms.len());
        let mut runtime_arms = Vec::with_capacity(arms.len());
        for ((arm, confidence), usage) in arms
            .iter()
            .zip(confidence_cells.iter())
            .zip(usage_cells.iter())
        {
            let args = evaluate_typed_args(arm.args.as_ref(), expr_ctx, scopes, &step.name)?;
            let runner = Arc::clone(&arm.runner);
            let step_label = format!("{}::{}", node.speculate, arm.node.label());
            let confidence = Arc::clone(confidence);
            let usage = Arc::clone(usage);
            let input = current.clone();
            runtime_arms.push((
                arm.node.label(),
                Box::pin(run_typed_runner_direct(
                    step_label,
                    runner,
                    crate::StepInvocation::new(input, args),
                    confidence,
                    usage,
                )) as BoxFut<Value>,
            ));
        }
        let builder = ctx.speculate(&node.speculate, runtime_arms);
        let mut usage_iter = usage_cells.iter();
        let report = move |_arm: &str| {
            usage_iter
                .next()
                .and_then(|cell| cell.lock().unwrap().take())
        };
        let output = match node.mode {
            SpeculateMode::PickBest => {
                builder
                    .pick_best_by_metered(
                        |value: &Value| {
                            value.get("score").and_then(Value::as_f64).unwrap_or(0.0) as f32
                        },
                        report,
                    )
                    .await
            }
            SpeculateMode::FirstOk => builder.first_ok_metered(report).await,
        }?;
        record_typed_result(expr_ctx, &step.name, &output, None);
        Ok(output)
    }

    async fn execute_typed_loop(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        current: Value,
        expr_ctx: &mut ExprContext,
        scopes: &mut RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        match &step.kind {
            TypedStepKind::ForEach {
                node,
                items,
                bindings,
                body,
                break_if,
            } => {
                let values = items
                    .evaluate_scoped(expr_ctx, scopes)
                    .map_err(|error| CruxErr::step_failed(&step.name, error.to_string()))?
                    .as_array()
                    .cloned()
                    .ok_or_else(|| {
                        CruxErr::step_failed(
                            &step.name,
                            "for_each items did not resolve to an array",
                        )
                    })?;
                // `break_if` forces sequential execution: later iterations
                // cannot be scheduled before the break condition is known.
                if node.parallel && break_if.is_none() {
                    return self
                        .execute_typed_parallel_iterations(
                            ctx, step, node, bindings, body, current, values, expr_ctx, scopes,
                        )
                        .await;
                }
                self.execute_typed_iterations(
                    ctx,
                    step,
                    bindings,
                    body,
                    break_if.as_ref(),
                    current,
                    values.into_iter().map(Some),
                    expr_ctx,
                    scopes,
                )
                .await
            }
            TypedStepKind::While {
                bindings,
                condition,
                body,
                break_if,
                ..
            } => {
                let mut output = current;
                let mut index = 0;
                while evaluate_typed_bool(condition, expr_ctx, scopes, &step.name)? {
                    let (value, should_break) = self
                        .execute_typed_iteration(
                            ctx,
                            step,
                            bindings,
                            body,
                            break_if.as_ref(),
                            output,
                            index,
                            None,
                            expr_ctx,
                            scopes,
                        )
                        .await?;
                    output = value;
                    index += 1;
                    if should_break {
                        break;
                    }
                }
                record_typed_result(expr_ctx, &step.name, &output, None);
                Ok(output)
            }
            TypedStepKind::Repeat {
                node,
                bindings,
                body,
                break_if,
            } => {
                self.execute_typed_iterations(
                    ctx,
                    step,
                    bindings,
                    body,
                    break_if.as_ref(),
                    current,
                    (0..node.count).map(|_| None),
                    expr_ctx,
                    scopes,
                )
                .await
            }
            TypedStepKind::Poll {
                node,
                bindings,
                body,
                until,
            } => {
                let mut output = current;
                let mut index = 0_u32;
                loop {
                    let (value, done) = self
                        .execute_typed_iteration(
                            ctx,
                            step,
                            bindings,
                            body,
                            Some(until),
                            output,
                            index as usize,
                            None,
                            expr_ctx,
                            scopes,
                        )
                        .await?;
                    output = value;
                    index += 1;
                    if done || node.max_attempts.is_some_and(|max| index >= max) {
                        break;
                    }
                    if let Some(milliseconds) = node.interval_ms {
                        tokio::time::sleep(std::time::Duration::from_millis(milliseconds)).await;
                    }
                }
                record_typed_result(expr_ctx, &step.name, &output, None);
                Ok(output)
            }
            _ => unreachable!("execute_typed_loop only accepts typed loop nodes"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_iterations<I>(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        bindings: &crate::ir::TypedLoopBindings,
        body: &[TypedStep],
        break_if: Option<&crate::ir::TypedValue>,
        mut output: Value,
        items: I,
        expr_ctx: &mut ExprContext,
        scopes: &mut RuntimeScopes,
    ) -> Result<Value, CruxErr>
    where
        I: IntoIterator<Item = Option<Value>>,
    {
        for (index, item) in items.into_iter().enumerate() {
            let (value, should_break) = self
                .execute_typed_iteration(
                    ctx, step, bindings, body, break_if, output, index, item, expr_ctx, scopes,
                )
                .await?;
            output = value;
            if should_break {
                break;
            }
        }
        record_typed_result(expr_ctx, &step.name, &output, None);
        Ok(output)
    }

    /// Run `for_each` iterations concurrently, bounded by `max_concurrency`,
    /// then merge their traces in item order.
    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_parallel_iterations(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        node: &ForEachNode,
        bindings: &crate::ir::TypedLoopBindings,
        body: &[TypedStep],
        input: Value,
        items: Vec<Value>,
        expr_ctx: &mut ExprContext,
        scopes: &RuntimeScopes,
    ) -> Result<Value, CruxErr> {
        let concurrency = node
            .max_concurrency
            .unwrap_or(DEFAULT_MAX_CONCURRENCY)
            .max(1);
        let semaphore = Arc::new(tokio::sync::Semaphore::new(concurrency));
        let mut tasks = tokio::task::JoinSet::new();

        for (index, item) in items.into_iter().enumerate() {
            let permit = Arc::clone(&semaphore);
            let runner = Self::new(Arc::clone(&self.registry));
            let body = body.to_vec();
            let bindings = bindings.clone();
            let input = input.clone();
            let mut iteration_expr = expr_ctx.clone();
            let mut iteration_scopes = scopes.clone();
            let step_name = step.name.clone();
            tasks.spawn(async move {
                let _permit = permit
                    .acquire_owned()
                    .await
                    .map_err(|error| CruxErr::step_failed(&step_name, error.to_string()))?;
                iteration_scopes.push_iteration(&bindings, index, Some(item));
                let iteration_label = format!("{step_name}[{index}]");
                let mut iteration_ctx = CruxCtx::new(&iteration_label);
                let result = runner
                    .execute_typed_steps(
                        &mut iteration_ctx,
                        &body,
                        input,
                        &mut iteration_expr,
                        &mut iteration_scopes,
                    )
                    .await;
                let result = match result {
                    Ok(output) => {
                        let marker = output.clone();
                        iteration_ctx
                            .step(&iteration_label, move || async move {
                                Ok::<Value, CruxErr>(marker)
                            })
                            .await?;
                        Ok(output)
                    }
                    Err(error) => Err(error),
                };
                Ok::<_, CruxErr>((index, iteration_ctx.finalize(result), iteration_expr.steps))
            });
        }

        let mut completed = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            let iteration =
                joined.map_err(|error| CruxErr::step_failed(&step.name, error.to_string()))??;
            completed.push(iteration);
        }
        completed.sort_by_key(|(index, _, _)| *index);

        let mut last_output = input;
        for (_, trace, iteration_steps) in completed {
            ctx.append_trace_steps(trace.steps);
            last_output = trace.value?;
            expr_ctx.steps.extend(iteration_steps);
        }
        record_typed_result(expr_ctx, &step.name, &last_output, None);
        Ok(last_output)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_typed_iteration(
        &self,
        ctx: &mut CruxCtx,
        step: &TypedStep,
        bindings: &crate::ir::TypedLoopBindings,
        body: &[TypedStep],
        break_if: Option<&crate::ir::TypedValue>,
        input: Value,
        index: usize,
        item: Option<Value>,
        expr_ctx: &mut ExprContext,
        scopes: &mut RuntimeScopes,
    ) -> Result<(Value, bool), CruxErr> {
        scopes.push_iteration(bindings, index, item);
        let iteration = self
            .execute_typed_steps(ctx, body, input, expr_ctx, scopes)
            .await;
        let result = match iteration {
            Ok(output) => {
                let marker = output.clone();
                match ctx
                    .step(&format!("{}[{index}]", step.name), move || async move {
                        Ok::<Value, CruxErr>(marker)
                    })
                    .await
                {
                    Ok(_) => break_if
                        .map(|expression| {
                            evaluate_typed_bool(expression, expr_ctx, scopes, &step.name)
                        })
                        .transpose()
                        .map(|should_break| (output, should_break.unwrap_or(false))),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        };
        scopes.pop_iteration();
        result
    }

    fn execute_typed_steps<'a>(
        &'a self,
        ctx: &'a mut CruxCtx,
        steps: &'a [TypedStep],
        input: Value,
        expr_ctx: &'a mut ExprContext,
        scopes: &'a mut RuntimeScopes,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, CruxErr>> + Send + 'a>>
    {
        Box::pin(async move {
            let mut current = input;
            for step in steps {
                current = match &step.kind {
                    TypedStepKind::Handler(handler) => {
                        self.execute_typed_handler_step(ctx, handler, &current, expr_ctx, scopes)
                            .await?
                    }
                    TypedStepKind::Delegate { node } => {
                        self.execute_typed_delegate(ctx, node, &current, expr_ctx)
                            .await?
                    }
                    TypedStepKind::Pipe { node, stages } => {
                        self.execute_typed_pipe(ctx, step, node, stages, current, expr_ctx, scopes)
                            .await?
                    }
                    TypedStepKind::JoinAll { node, arms } => {
                        self.execute_typed_join(ctx, step, node, arms, &current, expr_ctx, scopes)
                            .await?
                    }
                    TypedStepKind::RouteOnConfidence {
                        node,
                        value,
                        branches,
                    } => {
                        self.execute_typed_route(
                            ctx, step, node, value, branches, &current, expr_ctx, scopes,
                        )
                        .await?
                    }
                    TypedStepKind::Speculate { node, arms } => {
                        self.execute_typed_speculation(
                            ctx, step, node, arms, &current, expr_ctx, scopes,
                        )
                        .await?
                    }
                    TypedStepKind::Poll { .. }
                    | TypedStepKind::ForEach { .. }
                    | TypedStepKind::While { .. }
                    | TypedStepKind::Repeat { .. } => {
                        self.execute_typed_loop(ctx, step, current, expr_ctx, scopes)
                            .await?
                    }
                };
            }
            Ok(current)
        })
    }

    /// Execute a `delegate:` node through the runtime's scoped delegation boundary.
    async fn execute_typed_delegate(
        &self,
        ctx: &mut CruxCtx,
        node: &DelegateNode,
        current_input: &Value,
        expr_ctx: &mut ExprContext,
    ) -> Result<Value, CruxErr> {
        let step_name = node.name.as_deref().unwrap_or(&node.delegate);
        let agent = self.registry.agent_binding(&node.delegate).ok_or_else(|| {
            CruxErr::step_failed(step_name, format!("agent not found: {}", node.delegate))
        })?;

        let input = current_input.clone();
        let budget = node.budget.as_ref().map(budget_from_def).transpose()?;
        let agent_name = node.delegate.clone();
        let executor = Arc::clone(&agent.contextual_runner);
        let output = ctx
            .delegate_registered(step_name, &agent_name, budget, move |child_ctx| {
                executor(child_ctx, input)
            })
            .await?;

        expr_ctx.steps.insert(
            step_name.to_string(),
            StepResult::scalar(output.clone(), None),
        );
        Ok(output)
    }
}

type UsageCell = Arc<Mutex<Option<(HandlerUsage, std::time::Duration)>>>;
type ConfidenceCell = Arc<Mutex<Option<f32>>>;

fn typed_usage_cells(count: usize) -> Vec<UsageCell> {
    (0..count).map(|_| Arc::new(Mutex::new(None))).collect()
}

fn typed_confidence_cells(count: usize) -> Vec<ConfidenceCell> {
    (0..count).map(|_| Arc::new(Mutex::new(None))).collect()
}

fn typed_confidence(cell: &ConfidenceCell) -> Option<f32> {
    *cell.lock().unwrap()
}

fn evaluate_typed_args(
    args: Option<&crate::ir::TypedValue>,
    expr_ctx: &ExprContext,
    scopes: &RuntimeScopes,
    step: &str,
) -> Result<Value, CruxErr> {
    args.map(|args| args.evaluate_scoped(expr_ctx, scopes))
        .transpose()
        .map_err(|error| CruxErr::step_failed(step, error.to_string()))
        .map(|args| args.unwrap_or(Value::Null))
}

fn evaluate_typed_bool(
    expression: &crate::ir::TypedValue,
    expr_ctx: &ExprContext,
    scopes: &RuntimeScopes,
    step: &str,
) -> Result<bool, CruxErr> {
    expression
        .evaluate_scoped(expr_ctx, scopes)
        .map_err(|error| CruxErr::step_failed(step, error.to_string()))?
        .as_bool()
        .ok_or_else(|| CruxErr::step_failed(step, ExprError::NotBoolean.to_string()))
}

fn record_typed_result(
    expr_ctx: &mut ExprContext,
    name: &str,
    output: &Value,
    confidence: Option<f32>,
) {
    expr_ctx.steps.insert(
        name.to_string(),
        StepResult::scalar(output.clone(), confidence),
    );
}

async fn run_typed_runner_direct(
    step_label: String,
    runner: Arc<dyn crate::StepRunner>,
    invocation: crate::StepInvocation,
    confidence_cell: ConfidenceCell,
    usage_cell: UsageCell,
) -> Result<Value, CruxErr> {
    validate_handler_invocation(&step_label, runner.metadata(), &invocation)?;
    let started = std::time::Instant::now();
    let execution = runner.run(invocation).await;
    *usage_cell.lock().unwrap() = Some((execution.usage, started.elapsed()));
    let output = execution.outcome?;
    validate_handler_output(&step_label, runner.metadata(), &output)?;
    *confidence_cell.lock().unwrap() = output.confidence;
    Ok(output.value)
}

fn compilation_failure(name: &str, diagnostics: &[crate::ValidationDiagnostic]) -> Crux<Value> {
    let details = diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.location, diagnostic.message))
        .collect::<Vec<_>>()
        .join("\n");
    let ctx = CruxCtx::new(name);
    ctx.finalize(Err(CruxErr::step_failed(
        name,
        format!("pipeline validation/compilation failed:\n{details}"),
    )))
}

// TODO(automation-6): Require metered usage from cost-bearing shell, plugin, and LLM handlers
// and fail closed before work starts when token or USD accounting is unavailable.
fn record_usage_cells<'a, M: InvocationMeter>(
    ctx: &mut M,
    labels: impl Iterator<Item = &'a str>,
    cells: &[UsageCell],
    source: Option<&CruxErr>,
) -> Result<(), CruxErr> {
    let mut first_label = None;
    let mut total_tokens = 0_u64;
    let mut total_duration = std::time::Duration::ZERO;
    let mut total_usd = Some(UsdAmount::ZERO);
    for (label, cell) in labels.zip(cells) {
        if let Some((usage, duration)) = cell.lock().unwrap().take() {
            first_label.get_or_insert(label);
            total_tokens = total_tokens.saturating_add(usage.tokens);
            total_duration = total_duration.saturating_add(duration);
            total_usd = match (total_usd, usage.usd) {
                (Some(total), Some(amount)) => total.checked_add(amount),
                _ => None,
            };
        }
    }
    let Some(label) = first_label else {
        return Ok(());
    };
    let usage = HandlerUsage {
        tokens: total_tokens,
        usd: total_usd,
    };
    ctx.record_invocation_usage(label, usage, total_duration)
        .map_err(|mut error| {
            if let Some(source) = source {
                attach_budget_source(&mut error, source.clone());
            }
            error
        })
}

async fn run_typed_step_once<M: InvocationMeter>(
    ctx: &mut M,
    step_label: &str,
    runner: Arc<dyn crate::StepRunner>,
    invocation: crate::StepInvocation,
    timeout_ms: Option<u64>,
) -> Result<(Value, Option<f32>), CruxErr> {
    ensure_declared_metering(
        step_label,
        runner.metadata().metering,
        ctx.requires_usage_metering(),
    )?;
    validate_handler_invocation(step_label, runner.metadata(), &invocation)?;
    let started_cell = Arc::new(Mutex::new(None));
    let confidence_cell = Arc::new(Mutex::new(None));
    let usage_cell = Arc::new(Mutex::new(None));
    let started = Arc::clone(&started_cell);
    let confidence = Arc::clone(&confidence_cell);
    let usage = Arc::clone(&usage_cell);
    let step_name = step_label.to_string();
    let invocation_result = ctx
        .invoke_budgeted_step(step_label, move || async move {
            *started.lock().unwrap() = Some(std::time::Instant::now());
            let output_step_name = step_name.clone();
            let future = async move {
                let execution = runner.run(invocation).await;
                *usage.lock().unwrap() = Some(execution.usage);
                let output = execution.outcome?;
                validate_handler_output(&output_step_name, runner.metadata(), &output)?;
                *confidence.lock().unwrap() = output.confidence;
                Ok::<Value, CruxErr>(output.value)
            };
            match timeout_ms {
                Some(milliseconds) => match tokio::time::timeout(
                    std::time::Duration::from_millis(milliseconds),
                    future,
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => Err(CruxErr::step_failed(
                        &step_name,
                        format!("step timed out after {milliseconds}ms"),
                    )),
                },
                None => future.await,
            }
        })
        .await;
    if !invocation_result.executed {
        return invocation_result
            .outcome
            .map(|value| (value, *confidence_cell.lock().unwrap()));
    }

    let usage = usage_cell
        .lock()
        .unwrap()
        .unwrap_or_else(HandlerUsage::unreported);
    let duration = started_cell
        .lock()
        .unwrap()
        .expect("executed invocation records its live start")
        .elapsed();
    if let Err(mut accounting_error) = ctx.record_invocation_usage(step_label, usage, duration) {
        if let Err(source) = invocation_result.outcome {
            attach_budget_source(&mut accounting_error, source);
        }
        return Err(accounting_error);
    }
    invocation_result
        .outcome
        .map(|value| (value, *confidence_cell.lock().unwrap()))
}

/// Reject a handler that does not declare metered usage, before it runs, when the
/// active budget enforces a token or USD limit.
///
/// Rejection reuses [`CruxErr::UnreportedCost`], the same error the budget tracker
/// raises after a run that failed to report usage. The handler is never invoked.
fn ensure_declared_metering(
    step: &str,
    metering: Metering,
    requires_metering: bool,
) -> Result<(), CruxErr> {
    if metering == Metering::Unreported && requires_metering {
        return Err(CruxErr::UnreportedCost {
            step: step.to_string(),
            source: None,
        });
    }
    Ok(())
}

fn validate_handler_invocation(
    step: &str,
    metadata: &crate::HandlerMetadata,
    invocation: &crate::StepInvocation,
) -> Result<(), CruxErr> {
    if let Some(schema) = &metadata.input_schema {
        schema.validate(invocation.input()).map_err(|violation| {
            CruxErr::step_failed(
                step,
                format!(
                    "handler '{}' input contract violated: {violation}",
                    metadata.name
                ),
            )
        })?;
    }
    validate_handler_args(step, metadata, invocation.args())
}

fn validate_handler_args(
    step: &str,
    metadata: &crate::HandlerMetadata,
    args: &Value,
) -> Result<(), CruxErr> {
    if args.is_null() && !metadata.args.has_required_args() {
        return Ok(());
    }

    let mut schema = crate::ObjectSchema::new();
    for argument in &metadata.args.args {
        schema = if argument.required {
            schema.required(&argument.name, argument.schema.clone())
        } else {
            schema.optional(&argument.name, argument.schema.clone())
        };
    }
    if metadata.args.allow_extra {
        schema = schema.additional(crate::ValueSchema::Dynamic);
    }
    crate::ValueSchema::object(schema)
        .validate(args)
        .map_err(|violation| {
            CruxErr::step_failed(
                step,
                format!(
                    "handler '{}' arguments contract violated: {violation}",
                    metadata.name
                ),
            )
        })
}

fn validate_handler_output(
    step: &str,
    metadata: &crate::HandlerMetadata,
    output: &crate::HandlerOutput,
) -> Result<(), CruxErr> {
    if let Some(schema) = &metadata.output_schema {
        schema.validate(&output.value).map_err(|violation| {
            CruxErr::step_failed(
                step,
                format!(
                    "handler '{}' output contract violated: {violation}",
                    metadata.name
                ),
            )
        })?;
    }

    match (metadata.confidence, output.confidence) {
        (Some(crate::ConfidenceCapability::Always), None) => Err(CruxErr::step_failed(
            step,
            format!(
                "handler '{}' confidence contract violated: expected handler to always report confidence",
                metadata.name
            ),
        )),
        (Some(crate::ConfidenceCapability::Never), Some(_)) => Err(CruxErr::step_failed(
            step,
            format!(
                "handler '{}' confidence contract violated: expected handler to never report confidence",
                metadata.name
            ),
        )),
        _ => Ok(()),
    }
}

fn attach_budget_source(error: &mut CruxErr, source: CruxErr) {
    match error {
        CruxErr::UnreportedCost {
            source: error_source,
            ..
        }
        | CruxErr::UsdBudgetExceeded {
            source: error_source,
            ..
        } => *error_source = Some(Box::new(source)),
        _ => {}
    }
}

/// Build the placeholder output value for a step/arm whose failure was tolerated
/// via `allow_failure: true` (#80). Carries enough metadata for downstream
/// expressions/consumers to detect and inspect the failure without a panic.
fn failed_allowed_value(err: &CruxErr) -> Value {
    serde_json::json!({
        "status": "failed_allowed",
        "error": err.to_string(),
    })
}

/// Evaluate a step's `expect:` clause against its handler output.
///
/// Looks up `exit_code`, `stdout`, `stderr` fields on the output value (the
/// convention used by shell-style handlers). Any configured check that fails
/// produces a descriptive `CruxErr::StepFailed`. Checks not configured in the
/// `expect:` block are skipped.
fn check_expect(step_name: &str, output: &Value, expect: &ExpectDef) -> Result<(), CruxErr> {
    if let Some(expected_code) = expect.exit_code {
        let actual = output.get("exit_code").and_then(|v| v.as_i64());
        if actual != Some(expected_code) {
            return Err(CruxErr::step_failed(
                step_name,
                format!(
                    "expect.exit_code mismatch: expected {expected_code}, got {}",
                    actual
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "<missing>".to_string())
                ),
            ));
        }
    }

    if let Some(needle) = &expect.stdout_contains {
        let actual = output.get("stdout").and_then(|v| v.as_str()).unwrap_or("");
        if !actual.contains(needle.as_str()) {
            return Err(CruxErr::step_failed(
                step_name,
                format!(
                    "expect.stdout_contains mismatch: stdout did not contain {needle:?} (stdout was {actual:?})"
                ),
            ));
        }
    }

    if let Some(needle) = &expect.stderr_contains {
        let actual = output.get("stderr").and_then(|v| v.as_str()).unwrap_or("");
        if !actual.contains(needle.as_str()) {
            return Err(CruxErr::step_failed(
                step_name,
                format!(
                    "expect.stderr_contains mismatch: stderr did not contain {needle:?} (stderr was {actual:?})"
                ),
            ));
        }
    }

    Ok(())
}

fn budget_from_def(def: &BudgetDef) -> Result<Budget, CruxErr> {
    let mut budgets = Vec::new();
    if let Some(tokens) = def.tokens {
        budgets.push(Budget::tokens(tokens));
    }
    if let Some(steps) = def.steps.or(def.calls) {
        budgets.push(Budget::steps(steps));
    }
    if let Some(duration_ms) = def.duration_ms {
        budgets.push(Budget::duration(std::time::Duration::from_millis(
            duration_ms,
        )));
    }
    if let Some(usd) = def.usd {
        budgets.push(Budget::usd(usd));
    } else if let Some(cost_cents) = def.cost_cents {
        let micros = cost_cents.checked_mul(10_000).ok_or_else(|| {
            CruxErr::step_failed(
                "budget",
                "cost_cents budget is too large to convert exactly to microdollars",
            )
        })?;
        budgets.push(Budget::usd(UsdAmount::from_micros(micros)));
    }
    Ok(match budgets.as_slice() {
        [] => Budget::default(),
        [_] => budgets.into_iter().next().unwrap_or_default(),
        _ => Budget::combined(budgets),
    })
}

/// Parse a range string like `[0.0, 0.5)` or `[0.8, 1.0]`.
fn parse_range(s: &str) -> ConfidenceRange {
    let s = s.trim();
    let inclusive_end = s.ends_with(']');
    let inner = &s[1..s.len() - 1];
    let parts: Vec<&str> = inner.split(',').collect();
    let lo: f32 = parts[0].trim().parse().expect("invalid range lower bound");
    let hi: f32 = parts[1].trim().parse().expect("invalid range upper bound");
    if inclusive_end {
        ConfidenceRange::inclusive(lo, hi)
    } else {
        ConfidenceRange::exclusive(lo, hi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Compile a valid test pipeline for the replay entry points.
    fn compile_for(registry: &HandlerRegistry, pipeline: &PipelineDef) -> TypedPipeline {
        crate::compile_pipeline(pipeline, registry, crate::CompileOptions::permissive())
            .into_artifact()
            .expect("test pipeline compiles")
    }

    fn compiled_counted_pipeline() -> (
        Runner,
        TypedPipeline,
        Arc<AtomicU32>,
        Arc<AtomicU32>,
        Arc<AtomicU32>,
    ) {
        let first_calls = Arc::new(AtomicU32::new(0));
        let second_calls = Arc::new(AtomicU32::new(0));
        let third_calls = Arc::new(AtomicU32::new(0));
        let mut registry = HandlerRegistry::new();

        for (name, calls) in [
            ("test::first", Arc::clone(&first_calls)),
            ("test::second", Arc::clone(&second_calls)),
            ("test::third", Arc::clone(&third_calls)),
        ] {
            registry.handler_value(name, move |input| {
                let calls = Arc::clone(&calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(input)
                }
            });
        }

        let pipeline = crate::load(
            "pipeline: bounded\nsteps:\n  - step: first\n    handler: test::first\n  - step: second\n    handler: test::second\n  - step: third\n    handler: test::third\n",
        )
        .unwrap();
        let compiled =
            crate::compile_pipeline(&pipeline, &registry, crate::CompileOptions::permissive())
                .into_artifact()
                .unwrap();
        (
            Runner::new(Arc::new(registry)),
            compiled,
            first_calls,
            second_calls,
            third_calls,
        )
    }

    /// Meter that only declares whether a token or USD budget is active.
    struct MeteringPolicyMeter {
        requires_metering: bool,
    }

    impl InvocationMeter for MeteringPolicyMeter {
        fn invoke_budgeted_step<'a, F, Fut, T>(
            &'a mut self,
            _name: &'a str,
            f: F,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = BudgetedInvocation<T>> + Send + 'a>>
        where
            F: FnOnce() -> Fut + Send + 'a,
            Fut: std::future::Future<Output = Result<T, CruxErr>> + Send + 'a,
            T: serde::Serialize + serde::de::DeserializeOwned + Send + 'a,
        {
            Box::pin(async move {
                BudgetedInvocation {
                    outcome: f().await,
                    executed: true,
                }
            })
        }

        fn reserve_invocations(&mut self, _count: u64) -> Result<(), CruxErr> {
            Ok(())
        }

        fn record_invocation_usage(
            &mut self,
            _step: &str,
            _usage: HandlerUsage,
            _duration: std::time::Duration,
        ) -> Result<(), CruxErr> {
            Ok(())
        }

        fn budget_usage(&self) -> crux_types::budget::BudgetUsage {
            crux_types::budget::BudgetUsage::default()
        }

        fn requires_usage_metering(&self) -> bool {
            self.requires_metering
        }
    }

    /// Typed runner that counts its invocations and echoes its input.
    struct CountingRunner {
        metadata: crate::HandlerMetadata,
        calls: Arc<AtomicU32>,
    }

    impl crate::StepRunner for CountingRunner {
        fn metadata(&self) -> &crate::HandlerMetadata {
            &self.metadata
        }

        fn run(&self, invocation: crate::StepInvocation) -> crate::StepFuture<'_> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (input, _args) = invocation.into_parts();
            Box::pin(
                async move { crate::HandlerExecution::free(Ok(crate::HandlerOutput::new(input))) },
            )
        }
    }

    #[tokio::test]
    async fn typed_unreported_runner_is_rejected_before_run_under_metered_budget() {
        let calls = Arc::new(AtomicU32::new(0));
        let runner: Arc<dyn crate::StepRunner> = Arc::new(CountingRunner {
            metadata: crate::HandlerMetadata::new("typed"),
            calls: Arc::clone(&calls),
        });
        let mut meter = MeteringPolicyMeter {
            requires_metering: true,
        };

        let result = run_typed_step_once(
            &mut meter,
            "typed",
            runner,
            crate::StepInvocation::new(Value::Null, Value::Null),
            None,
        )
        .await;

        assert!(matches!(
            result,
            Err(CruxErr::UnreportedCost { ref step, source: None }) if step == "typed"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn typed_reported_runner_runs_under_metered_budget() {
        let calls = Arc::new(AtomicU32::new(0));
        let runner: Arc<dyn crate::StepRunner> = Arc::new(CountingRunner {
            metadata: crate::HandlerMetadata::new("typed").metering(Metering::Reported),
            calls: Arc::clone(&calls),
        });
        let mut meter = MeteringPolicyMeter {
            requires_metering: true,
        };

        let (value, _) = run_typed_step_once(
            &mut meter,
            "typed",
            runner,
            crate::StepInvocation::new(serde_json::json!("ok"), Value::Null),
            None,
        )
        .await
        .expect("reported runner should run");

        assert_eq!(value, serde_json::json!("ok"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn token_budget_rejects_unreported_handler_before_it_runs() {
        let calls = Arc::new(AtomicU32::new(0));
        let c = Arc::clone(&calls);
        let mut reg = HandlerRegistry::new();
        reg.handler_value("test::unmetered", move |input: Value| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });
        let pipeline = crate::load(
            "pipeline: gated\nbudget:\n  tokens: 10\nsteps:\n  - step: unmetered\n    handler: test::unmetered\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(reg))
            .run(&pipeline, serde_json::json!({}))
            .await;

        assert!(matches!(
            result.value(),
            Err(CruxErr::UnreportedCost { step, .. }) if step.as_str() == "unmetered"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    /// Build a minimal pipeline with a single step that calls a counting handler.
    fn counting_pipeline() -> (PipelineDef, HandlerRegistry, Arc<AtomicU32>) {
        let counter = Arc::new(AtomicU32::new(0));
        let c = counter.clone();

        let mut reg = HandlerRegistry::new();
        reg.handler_value("test::count", move |input: Value| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });

        let pipeline = crate::load(
            "pipeline: replay_test\nsteps:\n  - step: count_step\n    handler: test::count\n",
        )
        .expect("valid pipeline");

        (pipeline, reg, counter)
    }

    #[tokio::test]
    async fn retry_accounts_failed_and_successful_attempts_exactly_once() {
        let attempts = Arc::new(AtomicU32::new(0));
        let called = attempts.clone();
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("flaky", move |input: Value| {
            let called = called.clone();
            async move {
                let attempt = called.fetch_add(1, Ordering::SeqCst);
                let usage = HandlerUsage::metered(0, UsdAmount::from_micros(1));
                if attempt == 0 {
                    crate::HandlerExecution::failure(
                        CruxErr::step_failed("flaky", "first attempt"),
                        usage,
                    )
                } else {
                    crate::HandlerExecution::success(crate::HandlerOutput::new(input), usage)
                }
            }
        });
        let pipeline = crate::load(
            "pipeline: retry_meter\nbudget:\n  usd: 0.000001\nsteps:\n  - step: flaky\n    retry:\n      count: 1\n      delay_ms: 0\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 2,
                ..
            })
        ));
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn on_error_accounts_failed_primary_and_fallback_exactly_once() {
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("primary", |_input: Value| async move {
            crate::HandlerExecution::failure(
                CruxErr::step_failed("primary", "failed"),
                HandlerUsage::metered(0, UsdAmount::from_micros(1)),
            )
        });
        registry.handler_metered("fallback", |input: Value| async move {
            crate::HandlerExecution::success(
                crate::HandlerOutput::new(input),
                HandlerUsage::metered(0, UsdAmount::from_micros(1)),
            )
        });
        let pipeline = crate::load(
            "pipeline: fallback_meter\nbudget:\n  usd: 0.000001\nsteps:\n  - step: primary\n    on_error:\n      handler: fallback\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 2,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn join_accounts_every_completed_parallel_arm_exactly_once() {
        let mut registry = HandlerRegistry::new();
        for name in ["one", "two"] {
            registry.handler_metered(name, |input: Value| async move {
                crate::HandlerExecution::success(
                    crate::HandlerOutput::new(input),
                    HandlerUsage::metered(0, UsdAmount::from_micros(1)),
                )
            });
        }
        let pipeline = crate::load(
            "pipeline: join_meter\nbudget:\n  usd: 0.000001\nsteps:\n  - join_all: both\n    arms: [one, two]\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 2,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn route_accounts_only_the_selected_handler_once() {
        let unselected = Arc::new(AtomicU32::new(0));
        let low_calls = unselected.clone();
        let mut registry = HandlerRegistry::new();
        registry.handler_free("score", |_input: Value| async move {
            Ok(crate::HandlerOutput::with_confidence(Value::Null, 0.9))
        });
        registry.handler_metered("high", |input: Value| async move {
            crate::HandlerExecution::success(
                crate::HandlerOutput::new(input),
                HandlerUsage::metered(0, UsdAmount::from_micros(1)),
            )
        });
        registry.handler_metered("low", move |input: Value| {
            let low_calls = low_calls.clone();
            async move {
                low_calls.fetch_add(1, Ordering::SeqCst);
                crate::HandlerExecution::success(
                    crate::HandlerOutput::new(input),
                    HandlerUsage::metered(0, UsdAmount::from_micros(1)),
                )
            }
        });
        let pipeline = crate::load(
            "pipeline: route_meter\nbudget:\n  usd: 0\nsteps:\n  - step: score\n  - route_on_confidence: route\n    value: \"{{ steps.score.confidence }}\"\n    routes:\n      - range: \"[0.0, 0.5)\"\n        label: low\n        handler: low\n      - range: \"[0.5, 1.0]\"\n        label: high\n        handler: high\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 1,
                ..
            })
        ));
        assert_eq!(unselected.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn selected_route_reserves_step_before_handler_invocation() {
        let selected_calls = Arc::new(AtomicU32::new(0));
        let calls = selected_calls.clone();
        let mut registry = HandlerRegistry::new();
        registry.handler_free("score", |_input: Value| async move {
            Ok(crate::HandlerOutput::with_confidence(Value::Null, 0.9))
        });
        registry.handler_value_free("selected", move |input: Value| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });
        let pipeline = crate::load(
            "pipeline: route_steps\nbudget: { steps: 1 }\nsteps:\n  - step: score\n  - route_on_confidence: route\n    value: \"{{ steps.score.confidence }}\"\n    routes:\n      - range: \"[0.0, 1.0]\"\n        label: selected\n        handler: selected\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;

        assert!(matches!(
            result.value(),
            Err(CruxErr::StepBudgetExceeded { .. })
        ));
        assert_eq!(selected_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn failed_paid_join_is_metered_exactly_once() {
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("paid_failure", |_input: Value| async move {
            crate::HandlerExecution::failure(
                CruxErr::step_failed("paid_failure", "provider failed"),
                HandlerUsage::metered(4, UsdAmount::from_micros(1)),
            )
        });
        let pipeline = crate::load(
            "pipeline: failed_join\nbudget: { usd: 0 }\nsteps:\n  - join_all: work\n    arms: [paid_failure]\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 1,
                source: Some(_),
                ..
            })
        ));
    }

    #[tokio::test]
    async fn failed_paid_route_is_metered_exactly_once() {
        let mut registry = HandlerRegistry::new();
        registry.handler_free("score", |_input: Value| async move {
            Ok(crate::HandlerOutput::with_confidence(Value::Null, 0.9))
        });
        registry.handler_metered("paid_failure", |_input: Value| async move {
            crate::HandlerExecution::failure(
                CruxErr::step_failed("paid_failure", "provider failed"),
                HandlerUsage::metered(4, UsdAmount::from_micros(1)),
            )
        });
        let pipeline = crate::load(
            "pipeline: failed_route\nbudget: { usd: 0 }\nsteps:\n  - step: score\n  - route_on_confidence: route\n    value: \"{{ steps.score.confidence }}\"\n    routes:\n      - range: \"[0.0, 1.0]\"\n        label: selected\n        handler: paid_failure\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 1,
                source: Some(_),
                ..
            })
        ));
    }

    #[tokio::test]
    async fn failed_paid_speculation_is_metered_exactly_once() {
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("paid_failure", |_input: Value| async move {
            crate::HandlerExecution::failure(
                CruxErr::step_failed("paid_failure", "provider failed"),
                HandlerUsage::metered(4, UsdAmount::from_micros(1)),
            )
        });
        let pipeline = crate::load(
            "pipeline: failed_speculation\nbudget: { usd: 0 }\nsteps:\n  - speculate: work\n    mode: first_ok\n    arms: [paid_failure]\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;
        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded {
                actual_micros: 1,
                source: Some(_),
                ..
            })
        ));
    }

    #[tokio::test]
    async fn legacy_budget_conversion_succeeds_for_pipeline_and_target() {
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("paid", |input: Value| async move {
            crate::HandlerExecution::success(
                crate::HandlerOutput::new(input),
                HandlerUsage::metered(0, UsdAmount::from_micros(10_000)),
            )
        });
        let runner = Runner::new(Arc::new(registry));
        let pipeline = crate::load(
            "pipeline: legacy\nbudget:\n  calls: 1\n  cost_cents: 1\nsteps:\n  - step: paid\n",
        )
        .unwrap();
        assert!(runner.run(&pipeline, Value::Null).await.value().is_ok());

        let cruxfile = crate::load_cruxfile(
            "project: legacy\ndefault: check\ntargets:\n  check:\n    budget:\n      calls: 1\n      cost_cents: 1\n    steps:\n      - step: paid\n",
        )
        .unwrap();
        let target = cruxfile.targets.get("check").unwrap();
        let budget = target.budget.as_ref().expect("target declares a budget");
        assert!(budget_from_def(budget).is_ok());
    }

    #[test]
    fn target_budget_rejects_cost_cents_overflow() {
        let overflow = u64::MAX / 10_000 + 1;
        let cruxfile = crate::load_cruxfile(&format!(
            "project: overflow\ndefault: check\ntargets:\n  check:\n    budget:\n      cost_cents: {overflow}\n    steps: []\n"
        ))
        .unwrap();
        let target = cruxfile.targets.get("check").unwrap();
        let budget = target.budget.as_ref().expect("target declares a budget");

        let error = budget_from_def(budget).unwrap_err();
        assert!(error.to_string().contains("cost_cents"));
    }

    #[tokio::test]
    async fn sequential_pipe_stops_after_first_over_budget_invocation() {
        let later_calls = Arc::new(AtomicU32::new(0));
        let later = later_calls.clone();
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("paid", |input: Value| async move {
            crate::HandlerExecution::success(
                crate::HandlerOutput::new(input),
                HandlerUsage::metered(0, UsdAmount::from_micros(2)),
            )
        });
        registry.handler_metered("later", move |input: Value| {
            let later = later.clone();
            async move {
                later.fetch_add(1, Ordering::SeqCst);
                crate::HandlerExecution::success(
                    crate::HandlerOutput::new(input),
                    HandlerUsage::metered(0, UsdAmount::from_micros(1)),
                )
            }
        });
        let pipeline = crate::load(
            "pipeline: pipe_budget\nbudget:\n  usd: 0.000001\nsteps:\n  - pipe: sequence\n    stages: [paid, later]\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;

        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded { .. })
        ));
        assert_eq!(later_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn sequential_speculation_stops_after_first_over_budget_invocation() {
        let later_calls = Arc::new(AtomicU32::new(0));
        let later = later_calls.clone();
        let mut registry = HandlerRegistry::new();
        registry.handler_metered("paid", |_input: Value| async move {
            crate::HandlerExecution::success(
                crate::HandlerOutput::new(serde_json::json!({"score": 1})),
                HandlerUsage::metered(0, UsdAmount::from_micros(2)),
            )
        });
        registry.handler_metered("later", move |_input: Value| {
            let later = later.clone();
            async move {
                later.fetch_add(1, Ordering::SeqCst);
                crate::HandlerExecution::success(
                    crate::HandlerOutput::new(serde_json::json!({"score": 2})),
                    HandlerUsage::metered(0, UsdAmount::from_micros(1)),
                )
            }
        });
        let pipeline = crate::load(
            "pipeline: speculate_budget\nbudget:\n  usd: 0.000001\nsteps:\n  - speculate: choices\n    mode: pick_best\n    arms: [paid, later]\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(registry))
            .run(&pipeline, Value::Null)
            .await;

        assert!(matches!(
            result.value(),
            Err(CruxErr::UsdBudgetExceeded { .. })
        ));
        assert_eq!(later_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn accounting_retains_all_dimensions_and_completed_reports_before_violation() {
        let mut ctx = CruxCtx::new("meter");
        ctx.set_budget(Budget::combined(vec![
            Budget::duration(std::time::Duration::ZERO),
            Budget::tokens(0),
            Budget::usd(UsdAmount::ZERO),
        ]));
        let cells = vec![
            Arc::new(Mutex::new(Some((
                HandlerUsage::metered(2, UsdAmount::from_micros(3)),
                std::time::Duration::from_millis(1),
            )))),
            Arc::new(Mutex::new(Some((
                HandlerUsage::metered(5, UsdAmount::from_micros(7)),
                std::time::Duration::from_millis(2),
            )))),
        ];

        let error = record_usage_cells(&mut ctx, ["a", "b"].into_iter(), &cells, None)
            .expect_err("completed usage must still report a violation");

        assert!(error.to_string().to_lowercase().contains("duration"));
        let usage = ctx.budget_usage();
        assert_eq!(usage.duration_ms, 3);
        assert_eq!(usage.tokens, 7);
        assert_eq!(usage.usd.map(UsdAmount::micros), Some(10));
    }

    #[tokio::test]
    async fn run_without_replay_executes_handler() {
        let (pipeline, reg, counter) = counting_pipeline();
        let runner = Runner::new(Arc::new(reg));

        let crux = runner.run(&pipeline, serde_json::json!({})).await;
        assert!(crux.value().is_ok());
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn run_with_replay_skips_cached_steps() {
        let (pipeline, reg, counter) = counting_pipeline();
        let compiled = compile_for(&reg, &pipeline);
        let runner = Runner::new(Arc::new(reg));

        // First run — handler executes, produces trace.
        let trace = runner.run(&pipeline, serde_json::json!({})).await;
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        // Second run — replay from first trace, handler should NOT execute again.
        let replayed = runner
            .run_compiled_with_replay(&compiled, serde_json::json!({}), &trace, ReplayMode::Strict)
            .await;
        assert!(replayed.value().is_ok());
        // Counter stays at 1 — the handler was not called during replay.
        assert_eq!(
            counter.load(Ordering::SeqCst),
            1,
            "handler should not re-execute during replay"
        );
    }

    #[tokio::test]
    async fn partial_replay_restores_completed_steps_and_reexecutes_failed_step() {
        let fetch_calls = Arc::new(AtomicU32::new(0));
        let evaluate_calls = Arc::new(AtomicU32::new(0));
        let finalize_calls = Arc::new(AtomicU32::new(0));
        let mut registry = HandlerRegistry::new();

        let calls = Arc::clone(&fetch_calls);
        registry.handler_value("test::fetch", move |_| {
            let calls = Arc::clone(&calls);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(serde_json::json!({"context": "ready"}))
            }
        });
        let calls = Arc::clone(&evaluate_calls);
        registry.handler_value("test::evaluate", move |input| {
            let calls = Arc::clone(&calls);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });
        let calls = Arc::clone(&finalize_calls);
        registry.handler_value("test::finalize", move |input| {
            let calls = Arc::clone(&calls);
            async move {
                let attempt = calls.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    Err(CruxErr::step_failed("finalize", "injected timeout"))
                } else {
                    Ok(input)
                }
            }
        });

        let pipeline = crate::load(
            "pipeline: partial_replay\nsteps:\n  - step: fetch\n    handler: test::fetch\n  - step: evaluate\n    handler: test::evaluate\n  - step: finalize\n    handler: test::finalize\n",
        )
        .unwrap();
        let compiled = compile_for(&registry, &pipeline);
        let runner = Runner::new(Arc::new(registry));
        let failed = runner.run(&pipeline, Value::Null).await;
        assert!(failed.value().is_err());

        let resumed = runner
            .run_compiled_with_replay(&compiled, Value::Null, &failed, ReplayMode::Strict)
            .await;

        assert!(resumed.value().is_ok(), "{:?}", resumed.value());
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 1);
        assert_eq!(evaluate_calls.load(Ordering::SeqCst), 1);
        assert_eq!(finalize_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            resumed
                .steps
                .iter()
                .map(|step| step.origin)
                .collect::<Vec<_>>(),
            vec![StepOrigin::Replayed, StepOrigin::Replayed, StepOrigin::Live,]
        );
        assert_eq!(resumed.steps[0].duration_ms, 0);
        assert_eq!(resumed.steps[1].duration_ms, 0);
    }

    #[tokio::test]
    async fn compiled_through_executes_named_prefix() {
        let (runner, pipeline, first, second, third) = compiled_counted_pipeline();

        let trace = runner
            .run_compiled_through(&pipeline, serde_json::json!({"value": 1}), "second")
            .await;

        assert!(trace.value().is_ok(), "{:?}", trace.value());
        assert_eq!(first.load(Ordering::SeqCst), 1);
        assert_eq!(second.load(Ordering::SeqCst), 1);
        assert_eq!(third.load(Ordering::SeqCst), 0);
        assert_eq!(
            trace
                .steps
                .iter()
                .map(|step| step.name.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
    }

    #[tokio::test]
    async fn compiled_through_replay_only_executes_new_step() {
        let (runner, pipeline, first, second, third) = compiled_counted_pipeline();
        let input = serde_json::json!({"value": 1});
        let first_trace = runner
            .run_compiled_through(&pipeline, input.clone(), "first")
            .await;

        let second_trace = runner
            .run_compiled_through_with_replay(
                &pipeline,
                input,
                &first_trace,
                ReplayMode::Strict,
                "second",
            )
            .await;

        assert!(second_trace.value().is_ok(), "{:?}", second_trace.value());
        assert_eq!(first.load(Ordering::SeqCst), 1);
        assert_eq!(second.load(Ordering::SeqCst), 1);
        assert_eq!(third.load(Ordering::SeqCst), 0);
        assert_eq!(second_trace.steps[0].origin, StepOrigin::Replayed);
        assert_eq!(second_trace.steps[1].origin, StepOrigin::Live);
    }

    #[tokio::test]
    async fn compiled_through_rejects_unknown_boundary() {
        let (runner, pipeline, first, second, third) = compiled_counted_pipeline();

        let trace = runner
            .run_compiled_through(&pipeline, Value::Null, "missing")
            .await;

        assert!(trace.value().is_err());
        assert!(
            trace
                .value()
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("unknown top-level step boundary 'missing'")
        );
        assert_eq!(first.load(Ordering::SeqCst), 0);
        assert_eq!(second.load(Ordering::SeqCst), 0);
        assert_eq!(third.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn compiled_through_strict_replay_rejects_changed_input() {
        let (runner, pipeline, first, second, third) = compiled_counted_pipeline();
        let first_trace = runner
            .run_compiled_through(&pipeline, serde_json::json!({"value": 1}), "first")
            .await;

        let changed = runner
            .run_compiled_through_with_replay(
                &pipeline,
                serde_json::json!({"value": 2}),
                &first_trace,
                ReplayMode::Strict,
                "second",
            )
            .await;

        assert!(changed.value().is_err());
        assert_eq!(first.load(Ordering::SeqCst), 1);
        assert_eq!(second.load(Ordering::SeqCst), 0);
        assert_eq!(third.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn compiled_through_strict_replay_rejects_changed_pipeline() {
        let (runner, pipeline, first, _, _) = compiled_counted_pipeline();
        let input = serde_json::json!({"value": 1});
        let first_trace = runner
            .run_compiled_through(&pipeline, input.clone(), "first")
            .await;

        let mut changed_definition = crate::load(
            "pipeline: bounded\nsteps:\n  - step: first\n    handler: test::first\n    timeout_ms: 99\n  - step: second\n    handler: test::second\n  - step: third\n    handler: test::third\n",
        )
        .unwrap();
        changed_definition.display = None;
        let changed = crate::compile_pipeline(
            &changed_definition,
            runner.registry.as_ref(),
            crate::CompileOptions::permissive(),
        )
        .into_artifact()
        .unwrap();
        let replayed = runner
            .run_compiled_through_with_replay(
                &changed,
                input,
                &first_trace,
                ReplayMode::Strict,
                "second",
            )
            .await;

        assert!(replayed.value().is_err());
        assert_eq!(first.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn compiled_through_allows_safe_prefix_before_confidence_dependency() {
        let mut registry = HandlerRegistry::new();
        registry.handler_value("test::first", |input| async move { Ok(input) });
        registry.handler_free("test::score", |_input| async move {
            Ok(crate::HandlerOutput::with_confidence(Value::Null, 0.9))
        });
        registry.handler_value("test::low", |input| async move { Ok(input) });
        registry.handler_value("test::high", |input| async move { Ok(input) });
        let definition = crate::load(
            "pipeline: confidence_prefix\nsteps:\n  - step: first\n    handler: test::first\n  - step: score\n    handler: test::score\n  - route_on_confidence: route\n    value: \"{{ steps.score.confidence }}\"\n    routes:\n      - range: \"[0.0, 0.5)\"\n        label: low\n        handler: test::low\n      - range: \"[0.5, 1.0]\"\n        label: high\n        handler: test::high\n",
        )
        .unwrap();
        let pipeline =
            crate::compile_pipeline(&definition, &registry, crate::CompileOptions::permissive())
                .into_artifact()
                .unwrap();
        let runner = Runner::new(Arc::new(registry));
        let input = serde_json::json!({"value": 1});
        let first_trace = runner
            .run_compiled_through(&pipeline, input.clone(), "first")
            .await;

        let prefix = runner
            .run_compiled_through_with_replay(
                &pipeline,
                input.clone(),
                &first_trace,
                ReplayMode::Strict,
                "score",
            )
            .await;
        assert!(prefix.value().is_ok(), "{:?}", prefix.value());

        let full = runner
            .run_compiled_through_with_replay(
                &pipeline,
                input,
                &prefix,
                ReplayMode::Strict,
                "route",
            )
            .await;
        assert!(full.value().is_err());
    }

    #[tokio::test]
    async fn replayed_step_under_usd_budget_consumes_no_usage() {
        let counter = Arc::new(AtomicU32::new(0));
        let called = counter.clone();
        let mut reg = HandlerRegistry::new();
        reg.handler_value_free("test::free", move |input: Value| {
            let called = called.clone();
            async move {
                called.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });
        let pipeline = crate::load(
            "pipeline: replay_budget\nbudget:\n  usd: 0\nsteps:\n  - step: free\n    handler: test::free\n",
        )
        .unwrap();
        let compiled = compile_for(&reg, &pipeline);
        let runner = Runner::new(Arc::new(reg));

        let first = runner.run(&pipeline, serde_json::json!({})).await;
        assert!(first.value().is_ok());
        let replayed = runner
            .run_compiled_with_replay(&compiled, serde_json::json!({}), &first, ReplayMode::Strict)
            .await;

        assert!(replayed.value().is_ok(), "{:?}", replayed.value());
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(replayed.steps[0].duration_ms, 0);
    }

    #[tokio::test]
    async fn pre_execution_step_rejection_preserves_error_and_records_no_duration() {
        let mut reg = HandlerRegistry::new();
        reg.handler_value_free("test::free", |input: Value| async move { Ok(input) });
        let pipeline = crate::load(
            "pipeline: rejected\nbudget:\n  steps: 0\n  usd: 0\nsteps:\n  - step: blocked\n    handler: test::free\n",
        )
        .unwrap();

        let result = Runner::new(Arc::new(reg))
            .run(&pipeline, serde_json::json!({}))
            .await;

        assert!(matches!(
            result.value(),
            Err(CruxErr::StepBudgetExceeded {
                limit: 0,
                attempted: 1
            })
        ));
        assert!(result.steps.is_empty());
    }

    #[tokio::test]
    async fn replay_strict_errors_on_step_name_mismatch() {
        let counter = Arc::new(AtomicU32::new(0));
        let c = counter.clone();

        let mut reg = HandlerRegistry::new();
        reg.handler_value("test::count", move |input: Value| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });

        // First pipeline has step named "alpha".
        let pipeline_a = crate::load(
            "pipeline: replay_test\nsteps:\n  - step: alpha\n    handler: test::count\n",
        )
        .expect("valid pipeline");

        // Second pipeline has step named "beta" at the same ordinal.
        let pipeline_b = crate::load(
            "pipeline: replay_test\nsteps:\n  - step: beta\n    handler: test::count\n",
        )
        .expect("valid pipeline");

        let registry = Arc::new(reg);
        let runner = Runner::new(Arc::clone(&registry));
        let trace = runner.run(&pipeline_a, serde_json::json!({})).await;
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        // Replay pipeline_b against pipeline_a's trace — name mismatch at ordinal 0.
        let compiled_b = compile_for(&registry, &pipeline_b);
        let replayed = runner
            .run_compiled_with_replay(
                &compiled_b,
                serde_json::json!({}),
                &trace,
                ReplayMode::Strict,
            )
            .await;
        assert!(
            replayed.value().is_err(),
            "strict replay with different step name should fail with mismatch"
        );
    }

    #[tokio::test]
    async fn replay_lenient_reexecutes_on_step_name_mismatch() {
        let counter = Arc::new(AtomicU32::new(0));
        let c = counter.clone();

        let mut reg = HandlerRegistry::new();
        reg.handler_value("test::count", move |input: Value| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(input)
            }
        });

        let pipeline_a = crate::load(
            "pipeline: replay_test\nsteps:\n  - step: alpha\n    handler: test::count\n",
        )
        .expect("valid pipeline");

        let pipeline_b = crate::load(
            "pipeline: replay_test\nsteps:\n  - step: beta\n    handler: test::count\n",
        )
        .expect("valid pipeline");

        let compiled_b = compile_for(&reg, &pipeline_b);
        let runner = Runner::new(Arc::new(reg));
        let trace = runner.run(&pipeline_a, serde_json::json!({})).await;
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        // Lenient mode: name mismatch returns Miss, so handler re-executes.
        let replayed = runner
            .run_compiled_with_replay(
                &compiled_b,
                serde_json::json!({}),
                &trace,
                ReplayMode::Lenient,
            )
            .await;
        assert!(replayed.value().is_ok());
        assert_eq!(
            counter.load(Ordering::SeqCst),
            2,
            "lenient replay should re-execute on step name mismatch"
        );
    }

    #[tokio::test]
    async fn trace_roundtrips_through_json() {
        let (pipeline, reg, _) = counting_pipeline();
        let runner = Runner::new(Arc::new(reg));

        let trace = runner.run(&pipeline, serde_json::json!({"x": 1})).await;

        // Serialize and deserialize — simulates --save-trace / --replay.
        let json = serde_json::to_string(&trace).expect("serialize trace");
        let restored: Crux<Value> = serde_json::from_str(&json).expect("deserialize trace");

        assert_eq!(trace.steps.len(), restored.steps.len());
        assert_eq!(trace.steps[0].name, restored.steps[0].name);
        assert_eq!(trace.steps[0].input_hash, restored.steps[0].input_hash);
    }

    #[tokio::test]
    async fn run_rejects_pipeline_with_validation_errors() {
        let yaml = r#"
pipeline: bad
steps:
  - step: s1
    handler: shell::nonexistent
"#;
        let pipeline = crate::load(yaml).unwrap();
        let mut reg = HandlerRegistry::new();
        // Register one shell:: handler so the namespace is known.
        reg.handler_value("shell::exec", |v: Value| async { Ok(v) });
        let runner = Runner::new(Arc::new(reg));
        let crux = runner.run(&pipeline, serde_json::json!({})).await;
        assert!(crux.value().is_err());
        let err = crux.value().unwrap_err();
        assert!(
            err.to_string().contains("validation"),
            "expected validation error, got: {err}"
        );
    }
}
