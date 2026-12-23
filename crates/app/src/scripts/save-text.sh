#!/bin/bash
# @ugot.name: Save text to Downloads
# Saves each conversation as a text file. The file is named after the
# conversation's number, because a subject from a stranger is no safe file name.
mail=$(cat)
get() { /usr/bin/plutil -extract "$1" raw -o - - <<<"$mail"; }
for (( c = 0; c < UGOT_COUNT; c++ )); do
  file="$HOME/Downloads/Ugot $(get "conversations.$c.id").txt"
  n=$(get "conversations.$c.messages")
  {
    printf '%s\n' "$(get "conversations.$c.subject")"
    for (( m = 0; m < n; m++ )); do
      printf '\n%s, %s\n\n%s\n' "$(get "conversations.$c.messages.$m.from.email")" "$(get "conversations.$c.messages.$m.date")" "$(get "conversations.$c.messages.$m.text")"
    done
  } > "$file" || exit 1
done
echo "Saved in Downloads"
