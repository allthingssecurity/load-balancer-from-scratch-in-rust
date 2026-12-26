#!/bin/bash
# The visitors: bash load.sh NAME ADDRESS SECONDS THREADS [direct]
N=$1; A=$2; S=$3; T=$4; ulimit -n 65536
w() { printf '%-8s %-22s ' "$N" "$1"; wrk -t"$T" -d"${S}s" --latency "${@:2}" | awk '/Requests\/sec/{r=$2} /99%/{p=$2} /Non-2xx/{e=$0} /Socket errors/{e=e $0} END{printf "%9d/s  99%% %s %s\n",r,p,e}'; }
h() { printf '%-8s %-22s ' "$N" "$1"; h2load -t"$T" -D"$S" "${@:2}" 2>&1 | awk '/^finished/{r=$4} /^requests:/{f=$10} /^status codes:/{c=$7+$9; if ($3+0==0) c="all"} END{printf "%9d/s  failed %s, 4xx and 5xx %s\n",r,f,c}'; }
if [ "$5" = direct ]; then w "nobody between, 1 KB" -c128 "http://$A:7301/k"; w "nobody between, 1 MB" -c32 "http://$A:7301/m"; exit; fi
w "layer 4, 1 KB" -c128 "http://$A:7501/k"
w "layer 4, 1 MB" -c32 "http://$A:7501/m"
w "layer 7, 1 KB" -c128 "http://$A:7500/k"
w "layer 7, 1 MB" -c32 "http://$A:7500/m"
h "sealed, 1 at a time" -c128 -m1 "https://$A:7543/k"
h "sealed, 32 at a time" -c16 -m32 "https://$A:7543/k"
