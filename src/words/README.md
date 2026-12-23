# Word lists

`src/names.rs` reads these two files to tell a name in a question ("zorbax", "host-17") from an ordinary word.

- `ordinary.txt`: English up to level 50 of [SCOWL](http://wordlist.aspell.net/) (American, British, Canadian and Australian spelling, taken from the npm package `wordlist-english` 1.2.1), about 1,400 words of the [software terms of cspell](https://github.com/streetsidesoftware/cspell-dicts/tree/main/dictionaries/software-terms) (npm package `@cspell/dict-software-terms` 5.4.16, MIT) that name no product or tool ("entrypoint", "deserialize"), and about 650 words of computing, days, months and languages added by hand. Lower case, one a line, sorted by bytes: the lookup is a binary search.
- `foreign.txt`: little words of eighteen other languages written in Latin letters. Two of them in a question mean it is not English, and then only codes count as names.

`COPYRIGHT` holds the notices that SCOWL and cspell ask to be kept with their words.
