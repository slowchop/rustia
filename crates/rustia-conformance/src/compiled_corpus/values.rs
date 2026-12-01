//! Stable cross-VM observations, including aliases and cycles among returned tables.
use super::*;

#[derive(Debug, PartialEq)]
enum Observed {
    Nil,
    Boolean(bool),
    Number(u64),
    String(Vec<u8>),
    Vector([u32; 3]),
    Object(usize),
}
#[derive(Debug, PartialEq)]
enum Object {
    Table(Vec<(Observed, Observed)>),
    Function,
    Userdata,
    Buffer(Vec<u8>),
}
#[derive(Debug, PartialEq)]
pub(super) struct Returns {
    values: Vec<Observed>,
    objects: Vec<Object>,
}

fn read(vm: &mut Vm, value: Value, seen: &mut Vec<Value>) -> rustia_vm::Result<Observed> {
    Ok(match value.kind() {
        ValueKind::Nil => Observed::Nil,
        ValueKind::Boolean => Observed::Boolean(value.as_bool().unwrap()),
        ValueKind::Number => Observed::Number(value.as_number().unwrap().to_bits()),
        ValueKind::String => Observed::String(vm.string_value_bytes(value)?.unwrap()),
        ValueKind::Vector => Observed::Vector(
            vm.vector_value_components(value)?
                .unwrap()
                .map(f32::to_bits),
        ),
        _ => {
            for (i, prior) in seen.iter().enumerate() {
                if vm.raw_equal_values(*prior, value)? {
                    return Ok(Observed::Object(i));
                }
            }
            let id = seen.len();
            seen.push(value);
            Observed::Object(id)
        }
    })
}
pub(super) fn observe(vm: &mut Vm, returned: &[Value]) -> Result<Returns> {
    let convert = |e: rustia_vm::Error| Error::new(e.to_string());
    let mut seen = Vec::new();
    let values = returned
        .iter()
        .map(|v| read(vm, *v, &mut seen).map_err(convert))
        .collect::<Result<_>>()?;
    let mut objects = Vec::new();
    while let Some(&value) = seen.get(objects.len()) {
        objects.push(match value.kind() {
            ValueKind::Function => Object::Function,
            ValueKind::Userdata => Object::Userdata,
            ValueKind::Buffer => {
                Object::Buffer(vm.buffer_value_bytes(value).map_err(convert)?.unwrap())
            }
            ValueKind::Table => {
                let mut after = Value::nil();
                let mut rows = Vec::new();
                while let Some((key, child)) =
                    vm.raw_table_next_value(value, after).map_err(convert)?
                {
                    rows.push((
                        read(vm, key, &mut seen).map_err(convert)?,
                        read(vm, child, &mut seen).map_err(convert)?,
                    ));
                    after = key;
                }
                Object::Table(rows)
            }
            other => return Err(Error::new(format!("unhandled guest result kind {other:?}"))),
        });
    }
    Ok(Returns { values, objects })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observes_return_arity_repeated_identity_cycles_and_binary_fields() {
        let capture = |source: &[u8]| {
            let profile = Profile::ReproducibleStandard;
            let program = compile_fixture(
                source,
                "table.luau",
                profile,
                ExperimentalO2Options::default(),
            )
            .unwrap();
            let mut vm = fixture_vm(profile, "table.luau");
            let values = vm.run_evidence_values(&program).unwrap();
            observe(&mut vm, &values).unwrap()
        };
        let cyclic = capture(br#"local t={v="a\0b"}; t.self=t; return t,t,nil"#);
        assert_eq!(
            cyclic,
            capture(br#"local t={v="a\0b"}; t.self=t; return t,t,nil"#)
        );
        assert_ne!(
            cyclic,
            capture(br#"local t={v="a\0b"}; t.self=t; return t,t"#)
        );
        assert_ne!(
            cyclic,
            capture(br#"local t={v="a\0b"}; t.self=t; return t,{},nil"#)
        );
        assert_ne!(
            cyclic,
            capture(br#"local t={v="a"}; t.self=t; return t,t,nil"#)
        );
    }
}
