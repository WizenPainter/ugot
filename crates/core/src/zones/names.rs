//! What big cities and countries are called in the languages of the app, where that is not their English name.

/// Without accents, as `plain` leaves them.
pub(super) const NAMES: &[(&str, &str)] = &[
    ("nueva york|nova york|nova iorque|纽约|紐約|ニューヨーク|뉴욕", "America/New_York"), ("洛杉矶|洛杉磯|ロサンゼルス|로스앤젤레스", "America/Los_Angeles"), ("旧金山|舊金山|サンフランシスコ|샌프란시스코", "America/Los_Angeles"), ("芝加哥|シカゴ|시카고", "America/Chicago"),
    ("ciudad de mexico|cidade do mexico|citta del messico|mexiko stadt|墨西哥城|メキシコシティ|멕시코시티", "America/Mexico_City"), ("圣保罗|聖保羅|サンパウロ|상파울루", "America/Sao_Paulo"), ("多伦多|多倫多|トロント|토론토", "America/Toronto"), ("温哥华|溫哥華|バンクーバー|밴쿠버", "America/Vancouver"),
    ("londres|londra|inglaterra|angleterre|inghilterra|reino unido|royaume-uni|regno unito|grossbritannien|伦敦|倫敦|英国|英國|ロンドン|イギリス|런던|영국", "Europe/London"), ("parigi|francia|franca|frankreich|巴黎|法国|法國|パリ|フランス|파리|프랑스", "Europe/Paris"),
    ("berlino|berlim|alemania|alemanha|allemagne|deutschland|germania|柏林|德国|德國|ベルリン|ドイツ|베를린|독일", "Europe/Berlin"), ("munchen|muenchen|monaco di baviera|慕尼黑|ミュンヘン|뮌헨", "Europe/Berlin"), ("madri|espana|espanha|espagne|spagna|spanien|马德里|馬德里|西班牙|マドリード|スペイン|마드리드|스페인", "Europe/Madrid"), ("barcellona|barcelone|巴塞罗那|巴塞隆納|バルセロナ|바르셀로나", "Europe/Madrid"),
    ("roma|italia|italie|italien|罗马|羅馬|意大利|義大利|ローマ|イタリア|로마|이탈리아", "Europe/Rome"), ("milan|milano|mailand|米兰|米蘭|ミラノ|밀라노", "Europe/Rome"), ("lisboa|lisbona|lisbonne|lissabon|里斯本|リスボン|리스본", "Europe/Lisbon"), ("viena|vienne|wien|维也纳|維也納|ウィーン|빈", "Europe/Vienna"), ("zurigo|苏黎世|蘇黎世|チューリッヒ|취리히", "Europe/Zurich"),
    ("bruselas|bruxelas|bruxelles|brussel|布鲁塞尔|布魯塞爾|ブリュッセル|브뤼셀", "Europe/Brussels"), ("阿姆斯特丹|アムステルダム|암스테르담", "Europe/Amsterdam"), ("estocolmo|stoccolma|斯德哥尔摩|斯德哥爾摩|ストックホルム|스톡홀름", "Europe/Stockholm"), ("varsovia|varsovie|varsavia|warschau|华沙|華沙|ワルシャワ|바르샤바", "Europe/Warsaw"), ("atenas|athenes|atene|athen|雅典|アテネ|아테네", "Europe/Athens"),
    ("moscu|moscou|mosca|moskau|莫斯科|モスクワ|모스크바", "Europe/Moscow"), ("estambul|istambul|伊斯坦布尔|伊斯坦堡|イスタンブール|이스탄불", "Europe/Istanbul"), ("迪拜|杜拜|ドバイ|두바이", "Asia/Dubai"), ("孟买|孟買|印度|ムンバイ|インド|뭄바이|인도", "Asia/Kolkata"),
    ("singapur|singapura|singapour|新加坡|シンガポール|싱가포르", "Asia/Singapore"), ("香港|홍콩|ホンコン", "Asia/Hong_Kong"), ("pekin|pequim|pechino|peking|北京|上海|中国|中國|베이징|상하이|중국", "Asia/Shanghai"), ("台北|臺北|台湾|台灣|타이베이|대만", "Asia/Taipei"),
    ("tokio|toquio|japon|japao|giappone|东京|東京|日本|도쿄|일본", "Asia/Tokyo"), ("seul|corea|coreia|coree|首尔|首爾|韩国|韓國|韓国|ソウル|서울|한국", "Asia/Seoul"), ("曼谷|バンコク|방콕", "Asia/Bangkok"), ("悉尼|雪梨|シドニー|시드니", "Australia/Sydney"), ("墨尔本|墨爾本|メルボルン|멜버른", "Australia/Melbourne"),
];

/// How much of the beginning is one of the names that are written without spaces.
pub fn at_the_start(s: &str) -> Option<usize> {
    NAMES.iter().flat_map(|n| n.0.split('|')).filter(|n| !n.is_ascii() && s.starts_with(n)).map(str::len).max()
}
