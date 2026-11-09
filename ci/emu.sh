#!/bin/bash
# Lance l'APK dans l'émulateur, prend des captures et garde le journal.
timeout 180 adb install -r emu.apk || exit 1
adb logcat -c
timeout 60 adb shell monkey -p fr.multiverse.rustcraft -c android.intent.category.LAUNCHER 1
for t in 10 40 90 150; do
  sleep $(( t - ${prev:-0} )); prev=$t
  timeout 30 adb exec-out screencap -p > emu-$t.png
done
PID=$(timeout 20 adb shell pidof fr.multiverse.rustcraft | tr -d '\r')
echo "pid=$PID" > emu-pid.txt
timeout 60 adb logcat -d > emu-full.txt
[ -n "$PID" ] && timeout 60 adb logcat -d --pid=$PID > emu-app.txt
timeout 30 adb shell dumpsys activity processes | grep -iA3 rustcraft | head -20 >> emu-pid.txt
grep -iE "rustcraft|wgpu|panic|FATAL|AndroidRuntime|DEBUG|NativeActivity|vulkan|ANR" emu-full.txt | tail -300 > emu-log.txt
tail -60 emu-log.txt
exit 0
