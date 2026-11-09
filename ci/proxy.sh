#!/bin/bash
# Proxy Velocity (25577) devant deux Paper 26.2 : « lobby » = ci/server (25565, pack pierre
# rouge) et « factions » = ci/server-b (25566, monde plat, sans pack). Lancer après ci/paper.sh.
set -e
cd ci
if [ ! -f velocity.jar ]; then
  v=$(curl -s https://fill.papermc.io/v3/projects/velocity | python3 -c "import json,sys;d=json.load(sys.stdin)['versions'];print(d[next(iter(d))][0])")
  echo "Velocity $v"
  url=$(curl -s https://fill.papermc.io/v3/projects/velocity/versions/$v/builds/latest | python3 -c "import json,sys;d=json.load(sys.stdin);print(d['downloads']['server:default']['url'])")
  curl -sL -o velocity.jar "$url"
fi
# Second serveur Paper
mkdir -p server-b && cd server-b
echo "eula=true" > eula.txt
cat > server.properties <<P
online-mode=false
server-port=25566
view-distance=6
simulation-distance=4
spawn-protection=0
level-type=minecraft\:flat
motd=rustcraft-b
gamemode=creative
P
cp ../server/ops.json .
nohup java -Xmx1G -jar ../paper.jar --nogui > ../server-b.out 2>&1 &
cd ..
# Velocity : premier lancement pour générer la config, puis réglages.
mkdir -p proxy && cd proxy
timeout 60 java -jar ../velocity.jar < /dev/null > ../proxy-init.out 2>&1 || true
python3 - <<'K'
import re
t = open("velocity.toml").read()
t = re.sub(r'(?m)^bind = .*$', 'bind = "0.0.0.0:25577"', t)
t = re.sub(r'(?m)^online-mode = .*$', 'online-mode = false', t)
t = re.sub(r'(?m)^player-info-forwarding-mode = .*$', 'player-info-forwarding-mode = "none"', t)
t = re.sub(r'(?m)^(\s*lobby = )".*"$', r'\1"127.0.0.1:25565"', t)
t = re.sub(r'(?m)^(\s*factions = )".*"$', r'\1"127.0.0.1:25566"', t)
open("velocity.toml", "w").write(t)
K
grep -nE '^(bind|online-mode|player-info-forwarding-mode)|^\s*(lobby|factions|minigames) =' velocity.toml
nohup java -Xmx512M -jar ../velocity.jar > ../proxy.out 2>&1 &
cd ..
for i in $(seq 1 180); do
  if grep -q 'Done (' server-b.out 2>/dev/null && grep -qE 'Done|Listening on' proxy.out 2>/dev/null; then echo "proxy prêt ($i s)"; exit 0; fi
  sleep 1
done
tail -30 server-b.out; tail -30 proxy.out; tail -30 proxy-init.out
exit 1
