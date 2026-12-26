#!/bin/bash
# Three servers that only say their names, and a desk that leads each visitor back: bash names.sh servers | desk ADDRESS
cd ~/lab; ulimit -n 65536
if [ "$1" = servers ]; then
  printf 'worker_processes 2; pid %s/names.pid; error_log /dev/null; events { worker_connections 4096; }\nhttp { access_log off; keepalive_requests 100000000;\n' "$PWD" > names.conf
  for n in 1:a 2:b 3:c; do echo "server { listen 740${n%:*}; location / { return 200 ${n#*:}; } }" >> names.conf; done; echo '}' >> names.conf
  [ -f names.pid ] && kill "$(cat names.pid)"; sleep 1; nginx -c "$PWD/names.conf"
else
  pkill -x usher; sleep 1
  printf 'open to all\ndesks 2\ndoor 7600\nlayer seven\ncookie place\nteam main same\ndoctor %s:7401\ndoctor %s:7402\ndoctor %s:7403\n' "$2" "$2" "$2" > names.txt
  nohup ./usher run names.txt > names.out 2>&1 &
  sleep 1
fi
