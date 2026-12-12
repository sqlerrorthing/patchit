//! Prints a class in a `javap -c`-like form, showing the tree structure:
//! labels, line numbers, frames and normalized instructions.
//!
//! ```text
//! cargo run --example dump -- path/to/Foo.class [methodName]
//! ```

use patchit_classfile::{ClassNode, Insn};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: dump <file.class> [method]");
    let filter = args.next();
    let bytes = std::fs::read(path).expect("read class file");
    let class = ClassNode::parse(&bytes).unwrap_or_else(|e| panic!("{e}"));

    println!(
        "class {} (version {}.{}, access {:?})",
        class.name, class.major_version, class.minor_version, class.access
    );
    if let Some(s) = &class.super_name {
        println!("  extends {s}");
    }
    for i in &class.interfaces {
        println!("  implements {i}");
    }
    for f in &class.fields {
        println!("  field {} {} {:?}", f.name, f.desc, f.constant_value);
    }
    for m in &class.methods {
        if filter.as_ref().is_some_and(|f| m.name != f.as_str()) {
            continue;
        }
        println!("\n  method {}{} {:?}", m.name, m.desc, m.access);
        let Some(code) = &m.code else { continue };
        println!(
            "    max_stack={} max_locals={}",
            code.max_stack, code.max_locals
        );
        for insn in &code.insns {
            match insn {
                Insn::Label(l) => println!("   {l}:"),
                Insn::LineNumber { line, .. } => println!("      // line {line}"),
                Insn::Frame(f) => {
                    println!("      // frame locals={:?} stack={:?}", f.locals, f.stack)
                }
                Insn::Simple(op) => println!("      {op}"),
                Insn::Int(op, v) => println!("      {op} {v}"),
                Insn::Var(op, v) => println!("      {op} {v}"),
                Insn::Type(op, t) => println!("      {op} {t}"),
                Insn::Field {
                    op,
                    owner,
                    name,
                    desc,
                } => println!("      {op} {owner}.{name} : {desc}"),
                Insn::Method {
                    op,
                    owner,
                    name,
                    desc,
                    ..
                } => println!("      {op} {owner}.{name}{desc}"),
                Insn::InvokeDynamic {
                    name,
                    desc,
                    bootstrap,
                    args,
                } => {
                    println!(
                        "      invokedynamic {name}{desc} bsm={}.{} args={args:?}",
                        bootstrap.owner, bootstrap.name
                    )
                }
                Insn::Jump(op, l) => println!("      {op} {l}"),
                Insn::Ldc(c) => println!("      ldc {c:?}"),
                Insn::Iinc { var, incr } => println!("      iinc {var} {incr}"),
                Insn::TableSwitch {
                    low,
                    high,
                    default,
                    targets,
                } => {
                    let t: Vec<String> = targets.iter().map(|l| l.to_string()).collect();
                    println!(
                        "      tableswitch {low}..={high} [{}] default {default}",
                        t.join(", ")
                    )
                }
                Insn::LookupSwitch { default, pairs } => {
                    let t: Vec<String> = pairs.iter().map(|(k, l)| format!("{k}: {l}")).collect();
                    println!("      lookupswitch [{}] default {default}", t.join(", "))
                }
                Insn::MultiANewArray { desc, dims } => {
                    println!("      multianewarray {desc} {dims}")
                }
            }
        }
        for t in &code.try_catch_blocks {
            println!(
                "    try {} {} -> {} catch {:?}",
                t.start, t.end, t.handler, t.catch_type
            );
        }
        for v in &code.local_variables {
            println!(
                "    local #{} {} {} [{}, {})",
                v.index, v.name, v.desc, v.start, v.end
            );
        }
    }
}
