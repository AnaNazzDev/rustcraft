#!/bin/sh
# Pousse main vers GitHub en passant par le VPS (token du VPS)
set -e
cd /workspace/rustcraft
git bundle create /workspace/tmp/rc.bundle main >/dev/null 2>&1
scp -q -i /workspace/keep/ssh/resos_ed25519 -o UserKnownHostsFile=/workspace/keep/ssh/known_hosts /workspace/tmp/rc.bundle debian@149.202.61.187:/tmp/rc.bundle
sh tools/vps.sh 'set -e; rm -rf /tmp/rcpush; git clone -q /tmp/rc.bundle /tmp/rcpush -b main; cd /tmp/rcpush; git push -q --force "https://x-access-token:$GH_TOKEN@github.com/AnaNazzDev/rustcraft.git" main 2>&1 | sed "s/$GH_TOKEN/***/g"; rm -rf /tmp/rcpush /tmp/rc.bundle; echo pushed'
