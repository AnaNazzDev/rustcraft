#!/bin/sh
# Télécharge les artefacts du dernier run dans /workspace/tmp/rc-art (captures + apk)
set -e
sh /workspace/rustcraft/tools/gh.sh "/repos/AnaNazzDev/rustcraft/actions/runs?per_page=1" > /workspace/tmp/rc-run.json
RUN=${1:-$(python3 -c "import json;print(json.load(open('/workspace/tmp/rc-run.json'))['workflow_runs'][0]['id'])")}
mkdir -p /workspace/tmp/rc-art
for a in $(sh /workspace/rustcraft/tools/gh.sh /repos/AnaNazzDev/rustcraft/actions/runs/$RUN/artifacts | python3 -c "import json,sys;[print(f\"{a['id']}:{a['name']}\") for a in json.load(sys.stdin)['artifacts']]"); do
  id=${a%%:*}; n=${a##*:}
  sh /workspace/rustcraft/tools/vps.sh "curl -sL -o /tmp/rc-$n.zip -H \"Authorization: Bearer \$GH_TOKEN\" https://api.github.com/repos/AnaNazzDev/rustcraft/actions/artifacts/$id/zip"
  scp -q -i /workspace/keep/ssh/resos_ed25519 -o UserKnownHostsFile=/workspace/keep/ssh/known_hosts debian@149.202.61.187:/tmp/rc-$n.zip /workspace/tmp/
  unzip -oq /workspace/tmp/rc-$n.zip -d /workspace/tmp/rc-art
done
ls -la /workspace/tmp/rc-art
