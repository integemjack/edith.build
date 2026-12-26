#!/bin/bash
# 在 Linux 上造一台「远程机器」：单独的网络空间里一个真的 sshd，和这边隔着一段远路。文件是同一份。
# LOSS=3：每个方向丢百分之三的包；LIMIT=1：同 `ufw limit ssh`，三十秒里第六次来连就拒绝
# far.sh 来回毫秒 假模型的端口 → 之后 ssh far 就到那边；那边的 127.0.0.1:端口 照样是假模型
set -e
half=$(($1 / 2)); port=$2; me=$(id -un)
sudo ip netns add far
sudo ip link add near0 type veth peer name far0
sudo ip link set far0 netns far
sudo ip addr add 10.9.0.1/24 dev near0; sudo ip link set near0 up
sudo ip netns exec far ip addr add 10.9.0.2/24 dev far0
sudo ip netns exec far ip link set far0 up; sudo ip netns exec far ip link set lo up
sudo tc qdisc add dev near0 root netem delay "${half}ms" ${LOSS:+loss "$LOSS%"}
sudo ip netns exec far tc qdisc add dev far0 root netem delay "${half}ms" ${LOSS:+loss "$LOSS%"}
if [ -n "$LIMIT" ]; then
  new=(sudo ip netns exec far iptables -A INPUT -p tcp --dport 22 -m conntrack --ctstate NEW)
  "${new[@]}" -m recent --set
  "${new[@]}" -m recent --update --seconds 30 --hitcount 6 -j REJECT
fi
sudo mkdir -p /run/sshd ~/.ssh; sudo chown "$me" ~/.ssh; chmod 700 ~/.ssh
[ -f ~/.ssh/far ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/far
cat ~/.ssh/far.pub >> ~/.ssh/authorized_keys; chmod 600 ~/.ssh/authorized_keys
printf 'Host far\n  HostName 10.9.0.2\n  User %s\n  IdentityFile ~/.ssh/far\n' "$me" >> ~/.ssh/config; chmod 600 ~/.ssh/config
sudo ip netns exec far /usr/sbin/sshd -E /tmp/far-sshd.log
socat UNIX-LISTEN:/tmp/far-model.sock,fork TCP:127.0.0.1:"$port" > /dev/null 2>&1 &
sudo ip netns exec far socat TCP-LISTEN:"$port",bind=127.0.0.1,fork UNIX-CONNECT:/tmp/far-model.sock > /dev/null 2>&1 &
sleep 0.5
time ssh -T -o BatchMode=yes -o StrictHostKeyChecking=accept-new far 'echo 连上了 $(hostname)'
