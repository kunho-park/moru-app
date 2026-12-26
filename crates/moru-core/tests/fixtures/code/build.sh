#!/bin/sh
# Compiles the mods in src against the names in stubs and packs sample.jar. The tests read the jar; run this after
# a change to the sources, with a JDK of 21 or newer.
set -e
cd "$(dirname "$0")"
OUT="$(mktemp -d)"
trap 'rm -rf "$OUT"' EXIT
javac --release 17 -d "$OUT/stubs" $(find stubs -name '*.java')
javac --release 17 -cp "$OUT/stubs" -d "$OUT/sample" $(ls src/sample/*.java | grep -v Old)
javac --release 8 -Xlint:-options -cp "$OUT/stubs" -d "$OUT/sample" src/sample/Old.java
javac --release 17 -cp "$OUT/stubs" -d "$OUT/inner" src/inner/Inner.java
printf '{"schemaVersion": 1, "id": "inner", "version": "0.3"}\n' > "$OUT/inner/fabric.mod.json"
mkdir -p "$OUT/sample/META-INF/jarjar" "$OUT/sample/assets/sample/lang" "$OUT/sample/assets/sample/gui"
cp src/sample/machine.gui "$OUT/sample/assets/sample/gui/"
printf '[[mods]]\nmodId = "sample"\nversion = "1.2"\n' > "$OUT/sample/META-INF/mods.toml"
{
    printf '{"sample.title": "Sample Mod"'
    grep -io '"[^"]*gem[^"]*"' src/sample/Gems.java | awk '{ printf ", \"gem.%d\": %s", NR, $0 }'
    printf '}\n'
} > "$OUT/sample/assets/sample/lang/en_us.json"
DATE=2020-01-01T00:00:00Z
jar --create --no-manifest --date=$DATE --file "$OUT/sample/META-INF/jarjar/inner.jar" -C "$OUT/inner" .
jar --create --no-manifest --date=$DATE --file sample.jar -C "$OUT/sample" .
