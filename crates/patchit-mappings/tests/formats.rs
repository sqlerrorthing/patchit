use patchit_mappings::{Format, Mappings};

const TINY2: &str = "tiny\t2\t0\tofficial\tintermediary\tnamed
c\ta\tnet/minecraft/class_1\tnet/minecraft/entity/Player
\tc\tA player.
\tf\tI\tb\tfield_1\thealth
\tm\t(La;F)V\tc\tmethod_1\tdamage
\t\tp\t1\t\t\tsource
\tm\t()V\td\tmethod_2\ttick
c\ta$a\tnet/minecraft/class_1$class_2\tnet/minecraft/entity/Player$Abilities
c\te\tnet/minecraft/class_3\tnet/minecraft/World
\tf\tLjava/util/List;\ta\tfield_2\tplayers
\tf\tI\ta\tfield_3\tticks
";

#[test]
fn tiny_v2() {
    assert_eq!(Format::detect(TINY2), Some(Format::TinyV2));
    let m = Mappings::parse(TINY2).unwrap();
    assert_eq!(m.namespaces(), ["official", "intermediary", "named"]);
    assert_eq!(m.len(), 3);
    let r = m.remapper("named", "official").unwrap();
    assert_eq!(r.class("net/minecraft/entity/Player"), "a");
    assert_eq!(r.class("net/minecraft/entity/Player$Abilities"), "a$a");
    // Unknown inner class: mapped through its outer class.
    assert_eq!(r.class("net/minecraft/entity/Player$1"), "a$1");
    assert_eq!(r.class("java/lang/String"), "java/lang/String");
    assert_eq!(r.field("net/minecraft/entity/Player", "health", None), "b");
    assert_eq!(
        r.method(
            "net/minecraft/entity/Player",
            "damage",
            "(Lnet/minecraft/entity/Player;F)V"
        ),
        "c"
    );
    assert_eq!(
        r.method(
            "net/minecraft/entity/Player",
            "toString",
            "()Ljava/lang/String;"
        ),
        "toString"
    );
    // Same obfuscated field name with different types.
    assert_eq!(
        r.field("net/minecraft/World", "players", Some("Ljava/util/List;")),
        "a"
    );
    let r = m.remapper("official", "named").unwrap();
    assert_eq!(r.field("e", "a", Some("I")), "ticks");
    assert_eq!(r.field("e", "a", Some("Ljava/util/List;")), "players");
    // Ambiguous without a descriptor: kept.
    assert_eq!(r.field("e", "a", None), "a");
}

#[test]
fn member_refs() {
    let m = Mappings::parse(TINY2).unwrap();
    let r = m.remapper("named", "intermediary").unwrap();
    assert_eq!(
        r.member_ref("Lnet/minecraft/entity/Player;damage(Lnet/minecraft/entity/Player;F)V"),
        "Lnet/minecraft/class_1;method_1(Lnet/minecraft/class_1;F)V"
    );
    assert_eq!(
        r.member_ref("Lnet/minecraft/entity/Player;health:I"),
        "Lnet/minecraft/class_1;field_1:I"
    );
    assert_eq!(
        r.member_ref("net.minecraft.entity.Player.tick()V"),
        "net/minecraft/class_1.method_2()V"
    );
    // Parameters only, or a bare name: unique overload.
    assert_eq!(
        r.member_ref("Lnet/minecraft/entity/Player;tick"),
        "Lnet/minecraft/class_1;method_2"
    );
    assert_eq!(
        r.member_ref("Lnet/minecraft/entity/Player;damage(Lnet/minecraft/entity/Player;F)"),
        "Lnet/minecraft/class_1;method_1(Lnet/minecraft/class_1;F)"
    );
    // No owner: only the descriptor.
    assert_eq!(
        r.member_ref("tick(Lnet/minecraft/World;)V"),
        "tick(Lnet/minecraft/class_3;)V"
    );
    assert_eq!(
        r.member_ref("Lnet/minecraft/entity/Player;*"),
        "Lnet/minecraft/class_1;*"
    );
    assert_eq!(
        r.member_ref("Ljava/io/PrintStream;println(Ljava/lang/String;)V"),
        "Ljava/io/PrintStream;println(Ljava/lang/String;)V"
    );
}

#[test]
fn supers() {
    let m = Mappings::parse(TINY2).unwrap();
    let mut r = m.remapper("named", "official").unwrap();
    r.add_supers(
        "net/minecraft/entity/ServerPlayer",
        vec!["net/minecraft/entity/Player".into()],
    );
    assert_eq!(
        r.method("net/minecraft/entity/ServerPlayer", "tick", "()V"),
        "d"
    );
    assert_eq!(
        r.field("net/minecraft/entity/ServerPlayer", "health", Some("I")),
        "b"
    );
}

#[test]
fn tiny_v1() {
    let t = "v1\tofficial\tintermediary\nCLASS\ta\tnet/minecraft/class_1\nFIELD\ta\tI\tb\tfield_1\nMETHOD\ta\t(La;)V\tc\tmethod_1\n";
    assert_eq!(Format::detect(t), Some(Format::TinyV1));
    let m = Mappings::parse(t).unwrap();
    let r = m.remapper("official", "intermediary").unwrap();
    assert_eq!(r.method("a", "c", "(La;)V"), "method_1");
    assert_eq!(r.desc("(La;)V"), "(Lnet/minecraft/class_1;)V");
}

const PROGUARD: &str = "# compiler: R8
# {\"id\":\"sourceFile\"}
com.example.Game -> a:
# {\"fileName\":\"Game.java\",\"id\":\"sourceFile\"}
    int hp -> b
    java.lang.String[] names -> c
    1:4:void tick(int) -> d
    5:5:com.example.Game copy(com.example.Game,long[]):10:12 -> e
    6:6:void com.example.Util.inlined():3:3 -> d
    7:9:void <init>() -> <init>
com.example.Game$Inner -> a$a:
com.example.Util -> f:
";

#[test]
fn proguard() {
    assert_eq!(Format::detect(PROGUARD), Some(Format::ProGuard));
    let m = Mappings::parse(PROGUARD).unwrap();
    assert_eq!(m.namespaces(), ["named", "official"]);
    let c = m.class("com/example/Game").unwrap();
    assert_eq!(c.fields.len(), 2);
    assert_eq!(c.methods.len(), 3);
    let r = m.remapper("named", "official").unwrap();
    assert_eq!(r.method("com/example/Game", "tick", "(I)V"), "d");
    assert_eq!(
        r.method(
            "com/example/Game",
            "copy",
            "(Lcom/example/Game;[J)Lcom/example/Game;"
        ),
        "e"
    );
    assert_eq!(
        r.field("com/example/Game", "names", Some("[Ljava/lang/String;")),
        "c"
    );
    assert_eq!(r.class("com/example/Game$Inner"), "a$a");
    let r = m.remapper("official", "named").unwrap();
    assert_eq!(r.method("a", "e", "(La;[J)La;"), "copy");
}

#[test]
fn srg_family() {
    let srg = "PK: . net/minecraft\nCL: a net/minecraft/Game\nFD: a/b net/minecraft/Game/field_1_a\nMD: a/c (La;)V net/minecraft/Game/func_1_a (Lnet/minecraft/Game;)V\n";
    assert_eq!(Format::detect(srg), Some(Format::Srg));
    let m = Mappings::parse(srg).unwrap();
    let r = m.remapper("official", "srg").unwrap();
    assert_eq!(r.field("a", "b", None), "field_1_a");
    assert_eq!(r.method("a", "c", "(La;)V"), "func_1_a");

    let tsrg = "a net/minecraft/Game\n\tb field_1_a\n\tc (La;)V func_1_a\n";
    assert_eq!(Format::detect(tsrg), Some(Format::TsrgV1));
    let m = Mappings::parse(tsrg).unwrap();
    let r = m.remapper("official", "srg").unwrap();
    assert_eq!(r.method("a", "c", "(La;)V"), "func_1_a");
    assert_eq!(r.class("a"), "net/minecraft/Game");

    let tsrg2 = "tsrg2 obf srg id\na net/minecraft/Game 1\n\tb I f_1_ 2\n\tc (La;)V m_1_ 3\n\t\tstatic\n\t\t0 o p_1_ 4\n\td f_2_ 5\n";
    assert_eq!(Format::detect(tsrg2), Some(Format::TsrgV2));
    let m = Mappings::parse(tsrg2).unwrap();
    assert_eq!(m.namespaces(), ["obf", "srg", "id"]);
    let r = m.remapper("obf", "srg").unwrap();
    assert_eq!(r.field("a", "b", Some("I")), "f_1_");
    assert_eq!(r.field("a", "d", None), "f_2_");
    assert_eq!(r.method("a", "c", "(La;)V"), "m_1_");
}

#[test]
fn merge_mojmap_with_intermediary() {
    let moj = Mappings::parse(PROGUARD).unwrap();
    let inter = Mappings::parse(
        "tiny\t2\t0\tofficial\tintermediary\nc\ta\tnet/minecraft/class_1\n\tf\tI\tb\tfield_1\n\tm\t(I)V\td\tmethod_1\n\tm\t(La;[J)La;\te\tmethod_2\nc\tf\tnet/minecraft/class_2\n",
    )
    .unwrap();
    let mut both = moj.merge(&inter).unwrap();
    assert_eq!(both.namespaces(), ["official", "named", "intermediary"]);
    both.rename_namespace("named", "mojmap").unwrap();
    let r = both.remapper("mojmap", "intermediary").unwrap();
    assert_eq!(r.class("com/example/Game"), "net/minecraft/class_1");
    assert_eq!(r.method("com/example/Game", "tick", "(I)V"), "method_1");
    assert_eq!(
        r.method(
            "com/example/Game",
            "copy",
            "(Lcom/example/Game;[J)Lcom/example/Game;"
        ),
        "method_2"
    );
    assert_eq!(r.field("com/example/Game", "hp", Some("I")), "field_1");
    // Not in Intermediary: keeps the official name.
    assert_eq!(r.field("com/example/Game", "names", None), "c");
    assert_eq!(r.class("com/example/Util"), "net/minecraft/class_2");
}

#[test]
fn tiny_roundtrip_and_select() {
    let m = Mappings::parse(TINY2).unwrap();
    let two = m.select(&["named", "official"]).unwrap();
    assert_eq!(two.namespaces(), ["named", "official"]);
    let c = two.class("net/minecraft/entity/Player").unwrap();
    assert_eq!(
        c.methods[0].desc.as_deref(),
        Some("(Lnet/minecraft/entity/Player;F)V")
    );
    let text = two.to_tiny_v2();
    let back = Mappings::parse(&text).unwrap();
    assert_eq!(back.classes(), two.classes());
    // Fields without descriptors survive too.
    let srg = Mappings::parse("CL: a b\nFD: a/x b/y\n").unwrap();
    let back = Mappings::parse(&srg.to_tiny_v2()).unwrap();
    assert_eq!(back.classes(), srg.classes());
}
