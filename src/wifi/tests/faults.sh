#!/bin/sh
# SPDX-License-Identifier: ISC
# Every failure we can fake must stop the radio with a clear message, and leave
# the MCU in reset and DMA off. Runs inside the build container.
S=/w/src/wifi/tests/sim/run-sim.sh
L=/w/build/wifi-a8/simout
bad=0
t() {	# number name expected-message
	TMO=${4:-60} sh $S fault$1 probe fault:$1 > /dev/null
	c=$L/fault$1/console.log
	if grep -q "$3" $c && ! grep -q "wlan0 up ok\|STILL\|A8TEST EXCEPTION" $c &&
	   grep -q "driver removed, MCU in reset, DMA off" $c; then
		echo "PASS $2: $(grep -m1 "$3" $c | cut -c1-120)"
	else
		echo "FAIL $2"; bad=1
	fi
}
case $1 in
a)
t 1 "power domain off" "scpsys+608 is"
t 2 "MCU already ran" "power cycle needed"
t 3 "MCU does not boot" "MCU did not boot"
;;
b)
t 4 "ownership refused" "MCU keeps ownership"
t 5 "boot loader left DMA on" "DMA not idle"
t 7 "other chip revision" "unknown radio revision"
;;
c)
t 6 "calibration rejected" "staying off"
t 8 "firmware does not start" "firmware did not start"
t 9 "patch semaphore busy" "Failed to get patch semaphore"
;;
d)
# the marker of an earlier run can be cleared: starts as after power-on
sh $S fault10 probe fault:10 > /dev/null; c=$L/fault10/console.log
grep -q "marker of an earlier run cleared" $c && grep -q "wlan0 up ok" $c && echo "PASS stale marker cleared, radio starts" || { echo "FAIL stale marker"; bad=1; }
# both bands at once, then with a deaf band 1, then with firmware that dies later
sh $S both both > /dev/null; c=$L/both/console.log
grep -q "uplink joined" $c && grep -q "ap0 start AP ok" $c && ! grep -q "FAILED\|EXCEPTION\|BUG:" $c && echo "PASS client on 5 GHz and access point on 2.4 GHz together" || { echo "FAIL both bands"; bad=1; }
SILENT=band1 sh $S band1 both > /dev/null; c=$L/band1/console.log
grep -q "uplink up FAILED" $c && grep -q "ap0 start AP ok" $c && echo "PASS 5 GHz without answers: 2.4 GHz runs; $(grep -o "client steps took.*" $c)" || { echo "FAIL deaf band 1"; bad=1; }
SILENT=later sh $S later both > /dev/null; c=$L/later/console.log
grep -q "firmware is dead" $c && grep -q "interfaces up: \[\]" $c && echo "PASS firmware dies later: $(grep -o "held up for.*" $c)" || { echo "FAIL dying firmware"; bad=1; }
;;
esac
exit $bad
