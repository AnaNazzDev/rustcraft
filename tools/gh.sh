#!/bin/sh
# Appel API GitHub depuis le VPS : tools/gh.sh /repos/AnaNazzDev/rustcraft/actions/runs
sh /workspace/rustcraft/tools/vps.sh "curl -sL -H \"Authorization: Bearer \$GH_TOKEN\" -H 'Accept: application/vnd.github+json' 'https://api.github.com$1'"
