#!/bin/bash
# Lance l'APK dans l'émulateur, prend des captures et garde le journal.
adb install -r emu.apk || exit 1
adb logcat -c
adb shell monkey -p fr.multiverse.rustcraft -c android.intent.category.LAUNCHER 1
for t in 10 40 90 150; do
  sleep $(( t - ${prev:-0} )); prev=$t
  adb exec-out screencap -p > emu-$t.png
done
adb logcat -d > emu-full.txt
grep -iE "rustcraft|wgpu|panic|FATAL|AndroidRuntime|DEBUG" emu-full.txt | tail -300 > emu-log.txt
tail -60 emu-log.txt
exit 0
