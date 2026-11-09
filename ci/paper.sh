#!/bin/bash
# Lance un Paper 26.2 en offline-mode pour les tests du client.
set -e
cd ci
if [ ! -f paper.jar ]; then
  url=$(curl -s https://fill.papermc.io/v3/projects/paper/versions/26.2/builds/latest | python3 -c "import json,sys;d=json.load(sys.stdin);print(d['downloads']['server:default']['url'])")
  curl -sL -o paper.jar "$url"
fi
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
P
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
