#!/bin/sh
# État du dernier run CI ; avec "logs" : extrait filtré des jobs en échec.
sh /workspace/rustcraft/tools/gh.sh "/repos/AnaNazzDev/rustcraft/actions/runs?per_page=1" > /workspace/tmp/rc-run.json
RUN=$(python3 -c "import json;r=json.load(open('/workspace/tmp/rc-run.json'))['workflow_runs'][0];print(r['id']);import sys;print(r['status'],r['conclusion'],r['head_sha'][:7],file=sys.stderr)")
sh /workspace/rustcraft/tools/gh.sh "/repos/AnaNazzDev/rustcraft/actions/runs/$RUN/jobs" > /workspace/tmp/rc-jobs.json
python3 - <<'P'
import json
for j in json.load(open('/workspace/tmp/rc-jobs.json'))['jobs']:
    cur=[s['name'] for s in j['steps'] if s['status']=='in_progress']
    bad=[s['name'] for s in j['steps'] if s['conclusion']=='failure']
    print(j['id'],j['name'],j['status'],j['conclusion'],'en cours:',cur,'échec:',bad)
P
if [ "$1" = "logs" ]; then
  for J in $(python3 -c "import json;[print(j['id']) for j in json.load(open('/workspace/tmp/rc-jobs.json'))['jobs'] if j['conclusion']=='failure']"); do
    echo "=== job $J"
    sh /workspace/rustcraft/tools/gh.sh "/repos/AnaNazzDev/rustcraft/actions/jobs/$J/logs" | sed 's/^[0-9TZ:.-]* //' | grep -E "${2:-error|warning: unused|-->|ÉCHEC|panicked}" -A${3:-6} | head -${4:-200}
  done
fi
