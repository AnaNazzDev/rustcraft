#!/bin/sh
# Exécute une commande sur le VPS avec GH_TOKEN dispo (jamais affiché)
exec ssh -i /workspace/keep/ssh/resos_ed25519 -o UserKnownHostsFile=/workspace/keep/ssh/known_hosts -o StrictHostKeyChecking=accept-new debian@149.202.61.187 \
 "export GH_TOKEN=\$(sudo grep -E '^GITHUB_TOKEN=.+' /srv/orbit/.env | head -1 | cut -d= -f2-); $*"
