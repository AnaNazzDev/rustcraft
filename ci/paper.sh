#!/bin/bash
# Lance un Paper 26.2 en offline-mode pour les tests du client.
set -e
cd ci
if [ ! -f paper.jar ]; then
  url=$(curl -s https://fill.papermc.io/v3/projects/paper/versions/26.2/builds/latest | python3 -c "import json,sys;d=json.load(sys.stdin);print(d['downloads']['server:default']['url'])")
  curl -sL -o paper.jar "$url"
fi
# Resource pack de test servi en local, comme RaftMC (CraftEngine) : le serveur HTTP refuse
# les clients qui n'envoient pas les en-têtes X-Minecraft-* du jeu officiel. Le pack teste :
# - textures : pierre rouge, remplacée par une pierre verte dans un overlay du format 88 ;
# - police : un glyphe privé (U+E000) ajouté à minecraft:default ;
# - définition d'objet rctest:ruby : select gui → composite (cadre si custom_data
#   « items:rarity »=common) + rubis teinté par custom_model_data.colors[0].
mkdir -p pack-www && python3 - <<'K'
import io, json, struct, zlib, zipfile, hashlib
def png(w, h, rgba):
    raw = b"".join(b"\0" + b"".join(bytes(rgba(x, y)) for x in range(w)) for y in range(h))
    c = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + c(b"IDAT", zlib.compress(raw)) + c(b"IEND", b"")
stone = png(16, 16, lambda x, y: (220, 30, 30, 255) if (x // 4 + y // 4) % 2 else (150, 10, 10, 255))
green = png(16, 16, lambda x, y: (40, 210, 60, 255) if (x // 4 + y // 4) % 2 else (10, 120, 30, 255))
smile = png(8, 8, lambda x, y: (255, 220, 0, 255) if (x in (0, 7) or y in (0, 7) or (y == 2 and x in (2, 5)) or (y == 5 and 2 <= x <= 5)) else (0, 0, 0, 0))
ruby = png(16, 16, lambda x, y: (255, 255, 255, 255) if abs(x - 7.5) + abs(y - 7.5) < 6 else (0, 0, 0, 0))
bonetex = png(16, 16, lambda x, y: (240, 240, 240, 255) if (x // 4 + y // 4) % 2 else (90, 90, 200, 255))
hudbar = png(64, 16, lambda x, y: (10, 40, 60, 255) if x in (0, 63) or y in (0, 15) else (40, 220, 255, 255))
frame = png(16, 16, lambda x, y: (255, 200, 0, 255) if x in (0, 15) or y in (0, 15) else (0, 0, 0, 0))
J = lambda v: json.dumps(v)
buf = io.BytesIO()
with zipfile.ZipFile(buf, "w") as z:
    z.writestr("pack.mcmeta", J({"pack": {"min_format": [88, 0], "max_format": [99, 0], "description": "test rustcraft"},
                                 "overlays": {"entries": [{"min_format": [88, 0], "max_format": [99, 0], "directory": "ov88"},
                                                          {"formats": [10, 20], "directory": "ancien"}]}}))
    z.writestr("assets/minecraft/textures/block/stone.png", stone)
    z.writestr("ov88/assets/minecraft/textures/block/stone.png", green)
    z.writestr("ancien/assets/minecraft/textures/block/stone.png", stone)
    z.writestr("assets/minecraft/font/default.json", J({"providers": [{"type": "bitmap", "file": "rctest:font/smile.png", "ascent": 7, "height": 8, "chars": [""]}]}))
    z.writestr("assets/rctest/textures/font/smile.png", smile)
    z.writestr("assets/rctest/textures/item/ruby.png", ruby)
    z.writestr("assets/rctest/textures/item/frame.png", frame)
    z.writestr("assets/rctest/textures/item/bonetex.png", bonetex)
    # HUD façon BetterHud : police rctest:hud (référence + espace) dont le glyphe a un ascent
    # énorme (élément 7 : bit = (1024+7) << 13), replacé par le text.vsh du pack (10 %, 50 %).
    z.writestr("assets/rctest/textures/font/hudbar.png", hudbar)
    z.writestr("assets/rctest/font/hudref.json", J({"providers": [{"type": "bitmap", "file": "rctest:font/hudbar.png", "ascent": 10 - ((1031 << 13) + 4105), "height": 16, "chars": ["\ue100"]}]}))
    z.writestr("assets/rctest/font/hud.json", J({"providers": [{"type": "reference", "id": "rctest:hudref"}, {"type": "space", "advances": {"\ue1ff": -20}}]}))
    z.writestr("assets/minecraft/shaders/core/text.vsh", "#version 330\n#define HEIGHT_BIT 13\n#define MAX_BIT 10\n#define ADD_OFFSET 4095\n#define DEFAULT_OFFSET 10\n"
        "void main() {int id = 0;switch (id) {case 7:xGui = ui.x * 10.0 / 100.0;yGui = ui.y * 50.0 / 100.0;break;case 8:opacity = 0.05;break;}}\n")
    for m in ("ruby", "frame"):
        z.writestr(f"assets/rctest/models/item/{m}.json", J({"parent": "minecraft:item/generated", "textures": {"layer0": f"rctest:item/{m}"}}))
    ruby_model = {"type": "minecraft:model", "model": "rctest:item/ruby", "tints": [{"type": "minecraft:custom_model_data", "index": 0, "default": 16711680}]}
    z.writestr("assets/rctest/items/ruby.json", J({"model": {"type": "minecraft:select", "property": "minecraft:display_context", "cases": [
        {"when": "gui", "model": {"type": "minecraft:composite", "models": [
            {"type": "minecraft:condition", "property": "minecraft:component", "predicate": "minecraft:custom_data",
             "value": '{PublicBukkitValues: {"items:rarity": "common"}}',
             "on_true": {"type": "minecraft:model", "model": "rctest:item/frame"}, "on_false": {"type": "minecraft:empty"}},
            ruby_model]}}], "fallback": ruby_model}}))
    # Os façon ModelEngine : item_model -> modèle à éléments (0..16), teinte custom_model_data.
    face = lambda: {d: {"uv": [0, 0, 16, 16], "texture": "#0", "tintindex": 0} for d in ("north", "south", "east", "west", "up", "down")}
    z.writestr("assets/rctest/models/me/bone.json", J({"textures": {"0": "rctest:item/bonetex", "particle": "rctest:item/bonetex"},
        "elements": [{"from": [4, 0, 4], "to": [12, 8, 12], "faces": face()}, {"from": [6, 8, 6], "to": [10, 16, 10], "faces": face()}],
        "display": {"gui": {"rotation": [30, 45, 0]}}}))
    z.writestr("assets/rctest/items/bone.json", J({"model": {"type": "minecraft:model", "model": "rctest:me/bone",
        "tints": [{"type": "minecraft:custom_model_data", "index": 0, "default": 16777215}]}}))
open("pack-www/pack.zip", "wb").write(buf.getvalue())
open("pack-www/sha1", "w").write(hashlib.sha1(buf.getvalue()).hexdigest())
K
cat > pack-www/serve.py <<'K'
import http.server, os, sys
NEED = ["X-Minecraft-Username", "X-Minecraft-UUID", "X-Minecraft-Version", "X-Minecraft-Version-ID", "X-Minecraft-Pack-Format"]
class H(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        missing = [h for h in NEED if not self.headers.get(h)]
        ua = self.headers.get("User-Agent", "")
        print("requête", self.path, "UA:", ua, "manque:", missing, {h: self.headers.get(h) for h in NEED}, flush=True)
        if missing or not ua.startswith("Minecraft Java/"):
            self.send_error(403, "client non officiel")
            return
        super().do_GET()
os.chdir(os.path.dirname(os.path.abspath(__file__)))
http.server.ThreadingHTTPServer(("127.0.0.1", 8765), H).serve_forever()
K
nohup python3 pack-www/serve.py > pack-www.log 2>&1 &
mkdir -p server && cd server
echo "eula=true" > eula.txt
cat > server.properties <<P
online-mode=false
view-distance=6
simulation-distance=4
spawn-protection=0
level-seed=rustcraft
motd=rustcraft-ci
gamemode=creative
resource-pack=http://127.0.0.1:8765/pack.zip
resource-pack-sha1=$(cat ../pack-www/sha1)
require-resource-pack=true
enable-code-of-conduct=true
P
# Code de conduite (comme Hypixel) : le client doit l'accepter pour finir la configuration.
mkdir -p codeofconduct
printf 'Code de conduite de test Rustcraft.\nSoyez respectueux envers les autres joueurs.\nPas de triche.\n' | tee codeofconduct/en_us.txt > codeofconduct/fr_fr.txt
# Bot opérateur : UUID hors ligne = UUID v3 de "OfflinePlayer:Bot"
python3 - <<'U'
import hashlib, json, uuid
h = bytearray(hashlib.md5(b"OfflinePlayer:Bot").digest())
h[6] = (h[6] & 0x0f) | 0x30; h[8] = (h[8] & 0x3f) | 0x80
json.dump([{"uuid": str(uuid.UUID(bytes=bytes(h))), "name": "Bot", "level": 4, "bypassesPlayerLimit": False}], open("ops.json", "w"))
U
nohup java -Xmx2G -jar ../paper.jar --nogui > ../server.out 2>&1 &
for i in $(seq 1 180); do
  if grep -q 'Done (' ../server.out 2>/dev/null; then echo "serveur prêt ($i s)"; exit 0; fi
  sleep 1
done
tail -40 ../server.out
exit 1
