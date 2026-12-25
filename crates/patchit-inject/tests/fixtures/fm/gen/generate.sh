#!/bin/sh
# Applies mix/ShopMixin.java to fm/Shop.java with the original Mixin and
# MixinExtras and writes the classes the tests use to ../classes:
#   fm/Shop.class  as javac made it (what is in the "jar")
#   Shop.mixed     after the mixin (what the JVM would define)
#   fm/Item.class
# Needs a JDK 17+, curl and access to Maven repositories.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/lib" "$work/out"
fabric=https://maven.fabricmc.net
central=https://repo1.maven.org/maven2
for url in \
    "$fabric/net/fabricmc/sponge-mixin/0.16.5+mixin.0.8.7/sponge-mixin-0.16.5+mixin.0.8.7.jar" \
    "$central/io/github/llamalad7/mixinextras-common/0.5.0/mixinextras-common-0.5.0.jar" \
    "$central/com/google/guava/guava/33.3.1-jre/guava-33.3.1-jre.jar" \
    "$central/com/google/code/gson/gson/2.11.0/gson-2.11.0.jar" \
    "$central/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar" \
    "$fabric/org/ow2/asm/asm/9.8/asm-9.8.jar" \
    "$fabric/org/ow2/asm/asm-tree/9.8/asm-tree-9.8.jar" \
    "$fabric/org/ow2/asm/asm-commons/9.8/asm-commons-9.8.jar" \
    "$fabric/org/ow2/asm/asm-util/9.8/asm-util-9.8.jar" \
    "$fabric/org/ow2/asm/asm-analysis/9.8/asm-analysis-9.8.jar"
do
    # LIBS: a directory with jars downloaded before.
    file=$(basename "$url")
    if [ -f "${LIBS:-}/$file" ]; then cp "$LIBS/$file" "$work/lib"
    else (cd "$work/lib" && curl -sSfLO --retry 5 "$url"); fi
done
services=$work/out/META-INF/services
mkdir -p "$services"
echo svc.Service > "$services/org.spongepowered.asm.service.IMixinService"
echo svc.Bootstrap > "$services/org.spongepowered.asm.service.IMixinServiceBootstrap"
echo svc.Properties > "$services/org.spongepowered.asm.service.IGlobalPropertyService"
cat > "$work/out/gen.mixins.json" <<'JSON'
{"required": true, "minVersion": "0.8", "package": "mix", "compatibilityLevel": "JAVA_17",
 "mixins": ["ShopMixin"], "injectors": {"defaultRequire": 1}}
JSON
javac --release 17 -proc:none -cp "$work/lib/*" -d "$work/out" fm/*.java mix/*.java svc/*.java
mkdir -p ../classes/fm
java -cp "$work/out:$work/lib/*" svc.Generate ../classes/Shop.mixed
cp "$work/out/fm/Shop.class" "$work/out/fm/Item.class" ../classes/fm/
