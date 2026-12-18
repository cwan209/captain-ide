#!/bin/zsh
print -r -- '0123456789012345678901234567890123456789|'
print -r -- '中文测试，全角标点：“引号”《书名》！ |end'
print -r -- $'emoji: \U1F642 \U1F44D\U1F3FD \U1F468\u200d\U1F469\u200d\U1F467 \U1F1E8\U1F1F3 |end'
print -r -- $'combining: e\u0301 caf\u0065\u0301 n\u0303 |end'
print -r -- '┌──┬──┐ ╔══╗ ▁▂▃▄▅▆▇█ ⣿ |end'
print -r -- '└──┴──┘ ╚══╝ ░▒▓ ← → ↑ ↓ |end'
for i in {0..255}; do printf '\e[48;5;%dm ' $i; (( i % 64 == 63 )) && printf '\e[0m\n'; done
for i in {0..79}; do r=$(( 255 - i*255/79 )); g=$(( i*510/79 > 255 ? 510 - i*510/79 : i*510/79 )); b=$(( i*255/79 )); printf '\e[48;2;%d;%d;%dm ' $r $g $b; done; printf '\e[0m\n'
printf '\e[1mbold\e[0m \e[3mitalic\e[0m \e[4munderline\e[0m \e[9mstrike\e[0m \e[2mdim\e[0m \e[7mreverse\e[0m \e[4:3mcurly\e[0m \e[38;2;255;120;0mtruecolor-fg\e[0m |end\n'
