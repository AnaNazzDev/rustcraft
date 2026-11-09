#!/bin/bash
# Lance un Paper 26.2 en offline-mode pour les tests du client.
set -e
cd ci
if [ ! -f paper.jar ]; then
  url=$(curl -s https://fill.papermc.io/v3/projects/paper/versions/26.2/builds/latest | python3 -c "import json,sys;d=json.load(sys.stdin);print(d['downloads']['server:default']['url'])")
  curl -sL -o paper.jar "$url"
fi
# Resource pack de test servi en local : pierre rouge, pour vérifier les packs serveur.
mkdir -p pack-www && python3 - <<'K'
import io, struct, zlib, zipfile, hashlib
def png(w, h, rgba):
    raw = b"".join(b"\0" + b"".join(bytes(rgba(x, y)) for x in range(w)) for y in range(h))
    c = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + c(b"IDAT", zlib.compress(raw)) + c(b"IEND", b"")
stone = png(16, 16, lambda x, y: (220, 30, 30, 255) if (x // 4 + y // 4) % 2 else (150, 10, 10, 255))
buf = io.BytesIO()
with zipfile.ZipFile(buf, "w") as z:
    z.writestr("pack.mcmeta", '{"pack":{"pack_format":80,"description":"test rustcraft"}}')
    z.writestr("assets/minecraft/textures/block/stone.png", stone)
open("pack-www/pack.zip", "wb").write(buf.getvalue())
open("pack-www/sha1", "w").write(hashlib.sha1(buf.getvalue()).hexdigest())
K
(cd pack-www && nohup python3 -m http.server 8765 > ../pack-www.log 2>&1 &)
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
