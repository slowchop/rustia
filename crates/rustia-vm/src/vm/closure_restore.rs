//! Recreate a runtime closure in a candidate VM without running its creator.
use super::*;
use crate::diagnostic::DiagnosticSpan;

/// Opaque lexical address under a retained installer callback. The embedder
/// still pairs that callback with the same registration in the candidate VM.
pub struct RetainedClosureSite {
    source: Arc<str>,
    original: Option<Arc<Program>>,
    anchor: ClosureShape,
    path: Vec<ClosureStep>,
}

#[derive(PartialEq, Eq)]
struct ClosureShape {
    name: Option<String>,
    parameters: usize,
    parameter_types: Vec<RuntimeType>,
    vararg: bool,
    captures: Vec<(String, CaptureStorage)>,
}

struct ClosureStep {
    ordinal: usize,
    siblings: Option<Siblings>,
    shape: ClosureShape,
}

struct Siblings {
    selected: usize,
    spans: Option<Vec<DiagnosticSpan>>,
}

/// Capture bindings refer exclusively to values already retained in the
/// candidate VM. A value creates a private cell when the prototype needs one.
pub enum ClosureCaptureBinding<'a> {
    Value(&'a RetainedValue),
    ShareCell {
        function: &'a RetainedValue,
        index: usize,
    },
}

fn capture_storage(descriptor: UpvalueDescriptor) -> CaptureStorage {
    match descriptor {
        UpvalueDescriptor::ParentLocal(_) | UpvalueDescriptor::ParentUpvalue(_) => {
            CaptureStorage::SharedCell
        }
        UpvalueDescriptor::ParentLocalValue(_) | UpvalueDescriptor::ParentUpvalueValue(_) => {
            CaptureStorage::Direct
        }
    }
}

fn shape(function: &Function) -> Result<ClosureShape> {
    let captures = function
        .upvalues
        .iter()
        .enumerate()
        .map(|(index, descriptor)| {
            let name = function
                .upvalue_name(index)
                .ok_or_else(|| capture_error("closure site requires lexical capture names"))?;
            Ok((name.to_owned(), capture_storage(*descriptor)))
        })
        .collect::<Result<_>>()?;
    Ok(ClosureShape {
        name: function.debug_name.clone(),
        parameters: function.parameter_count,
        parameter_types: function.parameter_types.clone(),
        vararg: function.is_vararg,
        captures,
    })
}

fn children(function: &Function) -> impl Iterator<Item = (u32, usize)> + '_ {
    function
        .code
        .iter()
        .enumerate()
        .filter(|(_, step)| step.op == Opcode::LoadFunction)
        .filter_map(|(pc, step)| Some((u32::try_from(step.aux).ok()?, pc)))
}

fn creation_span(function: &Function, pc: usize) -> Option<DiagnosticSpan> {
    let at = function
        .source_map
        .binary_search_by_key(&pc, |source| source.pc)
        .ok()?;
    function.source_map[at].span
}

fn source_bytes(program: &Program, span: DiagnosticSpan) -> Option<&[u8]> {
    let start = span.start.checked_sub(program.diagnostic_prefix_bytes)?;
    let end = span.end.checked_sub(program.diagnostic_prefix_bytes)?;
    let source = program.diagnostic_source.as_ref()?.bytes();
    if start == end || end > program.diagnostic_mapped_length.unwrap_or(source.len()) {
        return None;
    }
    source.get(start..end)
}

fn prototype(program: &Program, index: Option<u32>) -> Result<&Function> {
    match index {
        None => Ok(&program.main),
        Some(index) => program
            .functions
            .get(index as usize)
            .ok_or_else(|| missing("closure site prototype is missing")),
    }
}

type ParentSite = (Option<u32>, usize);

fn parent_sites(program: &Program) -> Result<Vec<Option<ParentSite>>> {
    let mut parents = vec![None; program.functions.len()];
    let bodies = std::iter::once((None, &program.main)).chain(
        program
            .functions
            .iter()
            .enumerate()
            .map(|(index, body)| (Some(index as u32), body)),
    );
    for (parent, body) in bodies {
        for (ordinal, (child, _)) in children(body).enumerate() {
            let site = parents
                .get_mut(child as usize)
                .ok_or_else(|| missing("closure site prototype is missing"))?;
            if site.replace((parent, ordinal)).is_some() {
                return Err(capture_error(
                    "closure prototype has multiple creation sites",
                ));
            }
        }
    }
    Ok(parents)
}

fn matches_shape(program: &Program, child: u32, expected: &ClosureShape) -> bool {
    prototype(program, Some(child))
        .and_then(shape)
        .is_ok_and(|candidate| candidate == *expected)
}

fn unchanged_sibling(
    original: &Program,
    siblings: &Siblings,
    candidate: &Program,
    parent: &Function,
    sites: &[(u32, usize)],
) -> Option<u32> {
    let spans = siblings.spans.as_ref()?;
    if spans.len() != sites.len() {
        return None;
    }
    for (&old_span, &(_, pc)) in spans.iter().zip(sites) {
        let old = source_bytes(original, old_span)?;
        let new = source_bytes(candidate, creation_span(parent, pc)?)?;
        if old != new {
            return None;
        }
    }
    Some(sites.get(siblings.selected)?.0)
}

fn same_compiled_source(left: &Program, right: &Program) -> bool {
    left.main == right.main
        && left.functions == right.functions
        && left.logical_units() == right.logical_units()
        && left.constants().len() == right.constants().len()
        && left
            .constants()
            .iter()
            .zip(right.constants())
            .all(|(left, right)| match (left, right) {
                (Constant::Number(left), Constant::Number(right)) => {
                    left.to_bits() == right.to_bits()
                }
                _ => left == right,
            })
}

fn installed_prototype(kind: FunctionKind) -> Result<(u32, Option<u32>)> {
    match kind {
        FunctionKind::DynamicMain { program } => Ok((program, None)),
        FunctionKind::Bytecode {
            program: Some(program),
            prototype,
        } => Ok((program, Some(prototype))),
        _ => Err(capture_error(
            "closure site requires a retained script function",
        )),
    }
}

impl Vm {
    /// Compare mutable capture identity without exposing an engine slot.
    /// Values in distinct cells can compare equal without sharing storage.
    pub fn retained_captures_share_cell(
        &self,
        left: (&RetainedValue, usize),
        right: (&RetainedValue, usize),
    ) -> Result<bool> {
        let cell = |(function, index)| {
            let (handle, kind) = self.inspected_function(function)?;
            self.capture_prototype(kind)?;
            self.heap
                .function_capture(handle, index)
                .map(FunctionCapture::cell)
                .ok_or_else(|| capture_error("capture index is out of bounds"))
        };
        let left = cell(left)?;
        let right = cell(right)?;
        Ok(left.is_some() && left == right)
    }

    /// Record the lexical path of a nested closure owned by the same installed
    /// program as its anchor. No VM values enter the resulting site.
    pub fn retained_closure_site(
        &self,
        anchor: &RetainedValue,
        closure: &RetainedValue,
    ) -> Result<RetainedClosureSite> {
        let (_, anchor_kind) = self.inspected_function(anchor)?;
        let (_, closure_kind) = self.inspected_function(closure)?;
        let (program, start) = installed_prototype(anchor_kind)?;
        let (closure_program, end) = installed_prototype(closure_kind)?;
        if program != closure_program || end.is_none() || start == end {
            return Err(capture_error("closure is not nested under the anchor"));
        }
        let program = self.dynamic_program(program)?;
        let source = program
            .source_name
            .clone()
            .ok_or_else(|| capture_error("closure site requires a named source"))?;
        let anchor = shape(prototype(&program, start)?)?;
        let parents = parent_sites(&program)?;
        let mut path = Vec::new();
        let mut next = end;
        while next != start {
            let child = next.ok_or_else(|| capture_error("closure is outside the anchor"))?;
            let (parent, ordinal) = parents[child as usize]
                .ok_or_else(|| capture_error("closure is outside the anchor"))?;
            if path.len() == parents.len() {
                return Err(missing("cyclic closure site"));
            }
            let closure_shape = shape(prototype(&program, next)?)?;
            let body = prototype(&program, parent)?;
            let matching: Vec<_> = children(body)
                .filter(|(child, _)| matches_shape(&program, *child, &closure_shape))
                .collect();
            let siblings = if matching.len() == 1 {
                None
            } else {
                let selected = matching
                    .iter()
                    .position(|(prototype, _)| *prototype == child)
                    .ok_or_else(|| missing("selected closure site is missing"))?;
                let spans = matching
                    .iter()
                    .map(|(_, pc)| creation_span(body, *pc))
                    .collect();
                Some(Siblings { selected, spans })
            };
            path.push(ClosureStep {
                ordinal,
                siblings,
                shape: closure_shape,
            });
            next = parent;
        }
        path.reverse();
        Ok(RetainedClosureSite {
            source,
            original: path
                .iter()
                .any(|step| step.siblings.is_some())
                .then_some(program),
            anchor,
            path,
        })
    }

    /// Instantiate the candidate prototype in the anchor's environment and
    /// module cohort. The installer callback is never executed by this method.
    /// Changed source resolves each path step by its unique lexical shape.
    /// Same-shaped siblings keep their order when all their exact source
    /// slices match. With no retained source, exact compiled code is required.
    pub fn restore_retained_closure(
        &mut self,
        anchor: &RetainedValue,
        site: &RetainedClosureSite,
        bindings: &[ClosureCaptureBinding<'_>],
    ) -> Result<RetainedValue> {
        self.ensure_idle_capture_edit()?;
        let (anchor_handle, kind) = self.inspected_function(anchor)?;
        let (program_id, mut current) = installed_prototype(kind)?;
        let program = self.dynamic_program(program_id)?;
        if program.source_name.as_ref() != Some(&site.source)
            || shape(prototype(&program, current)?)? != site.anchor
        {
            return Err(capture_error("candidate closure anchor changed"));
        }
        let same_source = site
            .original
            .as_ref()
            .is_some_and(|original| same_compiled_source(original, &program));
        for step in &site.path {
            let parent = prototype(&program, current)?;
            let child = if same_source {
                children(parent)
                    .nth(step.ordinal)
                    .map(|(child, _)| child)
                    .filter(|child| matches_shape(&program, *child, &step.shape))
            } else {
                let matching: Vec<_> = children(parent)
                    .filter(|(child, _)| matches_shape(&program, *child, &step.shape))
                    .collect();
                match (&site.original, &step.siblings, matching.as_slice()) {
                    (Some(original), Some(siblings), _) => {
                        unchanged_sibling(original, siblings, &program, parent, &matching)
                    }
                    (_, None, [(child, _)]) => Some(*child),
                    _ => None,
                }
            };
            current =
                Some(child.ok_or_else(|| {
                    capture_error("candidate closure site is missing or ambiguous")
                })?);
        }
        let target = current.ok_or_else(|| missing("closure site has no target"))?;
        let target_shape = &site.path.last().expect("nonempty closure site").shape;
        if bindings.len() != target_shape.captures.len() {
            return Err(capture_error("candidate closure capture count changed"));
        }

        enum Binding {
            Ready(FunctionCapture),
            PrivateCell(Value),
        }

        let mut captures = Vec::with_capacity(bindings.len());
        let mut new_cells = 0;
        for (binding, (_, storage)) in bindings.iter().zip(&target_shape.captures) {
            let capture = match (binding, storage) {
                (ClosureCaptureBinding::Value(value), CaptureStorage::Direct) => {
                    Binding::Ready(FunctionCapture::direct(value.value(self)?))
                }
                (ClosureCaptureBinding::Value(value), CaptureStorage::SharedCell) => {
                    new_cells += 1;
                    Binding::PrivateCell(value.value(self)?)
                }
                (
                    ClosureCaptureBinding::ShareCell { function, index },
                    CaptureStorage::SharedCell,
                ) => {
                    let (handle, kind) = self.inspected_function(function)?;
                    self.capture_prototype(kind)?;
                    let capture = self
                        .heap
                        .function_capture(handle, *index)
                        .filter(|capture| capture.cell().is_some())
                        .ok_or_else(|| capture_error("candidate capture is not a shared cell"))?;
                    Binding::Ready(capture)
                }
                (ClosureCaptureBinding::ShareCell { .. }, CaptureStorage::Direct) => {
                    return Err(capture_error("candidate capture requires a direct value"));
                }
            };
            captures.push(capture);
        }
        let (_, Some((_, environment, cohort))) =
            self.heap
                .function_dispatch_data(anchor_handle)
                .ok_or_else(|| missing("closure anchor disappeared"))?
        else {
            return Err(missing("closure anchor lost its bytecode environment"));
        };
        let growth = self
            .heap
            .restored_closure_live_bytes(captures.len(), new_cells)
            .saturating_add(external_root_node_live_bytes())
            .saturating_add(if self.guest_transactions.is_empty() {
                0
            } else {
                size_of::<u64>()
            });
        // The anchor and every supplied value or donor closure remain rooted
        // across quota collection. No collection is needed during allocation.
        self.ensure_memory_growth(growth, &[])?;
        let captures = captures
            .into_iter()
            .map(|capture| match capture {
                Binding::Ready(capture) => Ok(capture),
                Binding::PrivateCell(value) => self
                    .heap
                    .alloc_upvalue(value)
                    .map(FunctionCapture::from_cell)
                    .ok_or_else(|| missing("closure upvalue handle overflow")),
            })
            .collect::<Result<Vec<_>>>()?;
        let function = self
            .heap
            .alloc_function_in_cohort(Some(program_id), target, captures, environment, cohort)
            .ok_or_else(|| missing("closure function handle overflow"))?;
        self.retain_value(Value::function(function))
    }
}
