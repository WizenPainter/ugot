#!/bin/bash
# @ugot.name: Copy as quote
# Puts the newest message of the conversation on the clipboard, as a quote.
mail=$(cat)
get() { /usr/bin/plutil -extract "$1" raw -o - - <<<"$mail"; }
last=$(( $(get conversations.0.messages) - 1 ))
from=$(get "conversations.0.messages.$last.from.email")
text=$(get "conversations.0.messages.$last.text")
{ printf '%s wrote:\n' "$from"; sed 's/^/> /' <<<"$text"; } | pbcopy
echo "Copied as a quote"
