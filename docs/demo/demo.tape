# README demo. Record it from the repo root:
#
#   cargo build --release -p knowwise
#   docs/demo/fetch-pdfs.sh
#   vhs docs/demo/demo.tape
#
# Needs vhs (https://github.com/charmbracelet/vhs).

Output docs/demo/demo.gif

Set Shell "bash"
Set FontSize 16
Set Width 1440
Set Height 660
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 40ms

Hide
Type "export PATH=$PWD/target/release:$PATH PS1='$ ' && cd /tmp/kw-demo/apollo && knowwise -q clean --yes; clear"
Enter
Show

Type "ls"
Sleep 400ms
Enter
Sleep 1.5s

Type "knowwise -q up ."
Sleep 400ms
Enter
Sleep 2s

Type "knowwise search 1202 alarm --limit 3"
Sleep 400ms
Enter
Sleep 4.5s

Type "clear"
Enter
Type "knowwise cat 'apollo-11-mission-report.pdf#page=62' --format human | head -24"
Sleep 400ms
Enter
Sleep 5s

Type "clear"
Enter
Type "knowwise search oxygen tank 2 failure --limit 2"
Sleep 400ms
Enter
Sleep 4.5s
