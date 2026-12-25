//! Words that are no terms of a glossary, as
//! [`super::words::push_words`] writes them.

/// They stand in most sentences and are passed over.
pub(super) const FUNCTION: &[&str] = &[
    "the|a|an|of|to|in|on|at|by|is|are|be|was|were|been|and|or|as|it|for|s|t|if|so|has|had|do|does|did",
    "der|die|das|dem|den|des|ein|eine|einen|einem|einer|eines|im|in|am|an|auf|zu|zum|zur|von|vom|bei|ist",
    "sind|war|waren|hat|hatte|hatten|und|oder|als|es|fur|mit|um|bis|aus|sie|er",
    "le|la|les|l|un|une|du|de|d|des|au|aux|en|et|ou|est|sont|a|ete|se|s|sur|par|pour|que|qui|qu|il|elle",
    "ve|bir|bu|da|de|ki|mi|mu|ile|o",
    "el|los|las|una|uno|del|al|y|es|con|por|para|lo|su",
    "il|gli|i|uno|di|della|dello|dei|delle|e|ed|sono|per|che|al|alla|nel|nella",
    "os|as|um|uma|do|dos|das|no|na|nos|nas|ao|sao|com",
    "het|een|van|op|te|zijn|met|voor|bij|er",
    "и|в|на|с|по|к|из|не|от|до|за|о|у|w|na|z|i|do|ze|od|jest|sa",
];

/// Greetings, thanks, requests, pronouns and words of time. A correction of
/// these is a matter of tone, not of terms.
pub(super) const STOP: &[&str] = &[
    // English
    "little|dear|hello|hi|thanks|thank|please|regards|sincerely|best|kind|kindly|could|would|should|shall|might",
    "must|will|want|need|have|with|from|that|this|these|those|there|their|your|yours|ours|they|them|what",
    "when|where|which|while|until|about|after|before|again|also|just|very|much|many|more|most|some|every",
    "each|other|another|here|however|therefore|because|although|today|tomorrow|yesterday|soon|looking",
    "forward|know|like|sure|welcome|sorry|unfortunately|can|you|we|my|our|not|can|may|now|then|still|only",
    // German
    "liebe|lieber|hallo|danke|dank|vielen|bitte|grusse|grussen|gruss|freundlichen|freundliche|geehrte",
    "geehrter|geehrten|sehr|konnte|konnten|konnen|kann|kannst|sollte|sollten|mussen|muss|wurde|wurden",
    "mochte|mochten|haben|habe|hast|sein|wird|werden|dein|deine|deinen|deinem|deiner|euch|eure|ihr|ihre",
    "ihren|ihrem|ihrer|ihnen|unser|unsere|nicht|noch|auch|aber|wenn|weil|dass|damit|dies|diese|dieser",
    "dieses|diesen|hier|dort|heute|morgen|gestern|immer|schon|mehr|alle|alles|jedoch|leider|gerne|gern|bald",
    "du|dich|dir|mich|mir|wir|uns|ich|heisst",
    // French
    "bonjour|bonsoir|salut|merci|cordialement|veuillez|pouvez|pourriez|pouvons|devez|devrait|voudrais",
    "voudriez|votre|vos|vous|notre|nos|nous|leur|leurs|avec|dans|cette|avez|avons|etre|mais|donc|alors|aussi",
    "encore|toujours|jamais|tres|plus|tout|tous|toute|toutes|cependant|malheureusement|aujourd|demain|hier",
    "cher|chere|chers|bientot|tu|ton|ta|tes|je",
    // Turkish
    "merhaba|sayin|lutfen|tesekkur|tesekkurler|ederim|ederiz|selam|saygilarimla|bizim|sizin|sizi|size|benim",
    "icin|ama|veya|cunku|bugun|yarin|burada|orada|daha|cok|butun|bazi|ancak|maalesef|gibi|kadar|sonra|once",
    "olarak|olan|yakinda|senin|sana|seni",
    // Spanish, Italian, Portuguese, Dutch
    "hola|gracias|favor|estimado|estimada|estimados|saludos|atentamente|podria|podrian|puede|pueden|puedes",
    "usted|ustedes|nuestro|nuestra|vuestro|tiene|este|esta|estos|estas|pero|tambien|cuando|ahora|manana|ayer",
    "pronto|lamentablemente|desafortunadamente|embargo|muy|muchas|buenos|dias",
    "ciao|buongiorno|grazie|prego|gentile|cordiali|saluti|potrebbe|potrebbero|puoi|vostro|vostra|nostro",
    "nostra|questo|questa|anche|quando|oggi|domani|ieri|purtroppo|tuttavia|molto|presto",
    "ola|obrigado|obrigada|caro|cara|prezado|prezada|atenciosamente|cumprimentos|poderia|voce|voces|nosso",
    "nossa|isso|tambem|hoje|amanha|ontem|infelizmente|porem|muito|breve",
    "hallo|dank|bedankt|alstublieft|beste|geachte|groet|groeten|vriendelijke|kunt|kunnen|zou|jouw|onze",
    "deze|maar|vandaag|gisteren|helaas|echter|binnenkort|graag",
    // Russian, Polish
    "здравствуите|здравствуй|здравствуйте|привет|спасибо|пожалуиста|пожалуйста|уважаемыи|уважаемый|уважаемая",
    "вы|вас|вам|ваш|ваша|ваше|ваши|мы|нас|нам|наш|можете|могли|можно|сегодня|завтра|вчера|однако|скоро",
    "dzien|dobry|czesc|dziekuje|dziekujemy|prosze|prosimy|szanowny|szanowna|pozdrawiam|panstwo|mozesz",
    "jednak|niestety|dzisiaj|jutro|wczoraj|wkrotce",
    // Chinese, Japanese, Korean
    "您好|你好|谢谢|謝謝|感谢|感謝|请问|請問|可以|需要|今天|明天|昨天|但是|因为|因為|所以|如果|已经|已經|非常",
    "现在|現在|没有|沒有|尊敬|能否|是否|尽快|盡快|抱歉|遗憾|一下|时候",
    "世話|今日|明日|昨日|場合|連絡|確認|失礼|恐縮|幸甚|至急|本日",
    "안녕|감사|부탁|오늘|내일|어제|그러나|하지만|죄송|저희",
];

/// Signs and endings between the terms of a text without spaces.
pub(super) const BREAKS: &[&str] = &[
    "我们|我們|你们|你們|他们|他們|您|的|了|很|吗|嗎|呢|吧",
    "습니다|입니다|합니다|됩니다|주세요|하세요|니다|세요",
];

/// Small words that aren't a part of the term beside them: articles, "is",
/// "and". A preposition can be one: "in stock".
pub(super) const OUTSIDE: &[&str] = &[
    "the|a|an|is|are|be|was|were|been|and|or|has|had|s",
    "der|die|das|dem|den|des|ein|eine|einen|einem|einer|eines|ist|sind|war|waren|hat|hatte|hatten|und|oder",
    "le|la|les|l|un|une|du|de|et|ou|est|sont|ete|que|qui|il|elle|ve|bir|da|ki",
    "el|los|las|una|uno|del|y|es|gli|i|lo|e|ed|sono|che|os|as|o|um|uma|het|een|zijn|и|jest|sa",
];

/// Words of which two forms have too little in common to see it.
pub(super) const IRREGULAR: &[&str] = &[
    "person|people",
    "man|men",
    "woman|women",
    "child|children",
    "foot|feet",
    "tooth|teeth",
    "life|lives",
    "wife|wives",
    "knife|knives",
];

/// Signs that are mostly words of their own beside a term, but can also be
/// a part of it.
pub(super) const ENDS: &str =
    "请請在和与與把被对對不这這那个個要会會已将將为為从從到于於并並或也都就还還又\
                               은는이가을를의에도로과와";

/// Further ones, at the beginning or the end of a Chinese term.
pub(super) const CHINESE_ENDS: &str = "给給向让讓是有跟由及";

/// Chinese words that begin with such a sign. "不" and "会" aren't here:
/// before a term they always belong to it.
pub(super) const CHINESE_WORDS: &[&str] = &[
    "被保|被告|对账|對帳|對賬|对照|對照|个人|個人|到期|到岸|从业|從業|就业|就業|并购|併購|还款|還款",
    "在线|在線|和解|与会|與會|请求|請求|请假|請假|要求|将来|將來|有限|有效|向导|嚮導|给付|給付",
];

/// Hiragana that may end the word before a Japanese term, or begin the one
/// after it: particles and endings of adjectives and verbs. With another one
/// beside it a term is a part of a word, as "物客" of "買い物客".
pub(super) const BEFORE_JAPANESE: &str = "のをはがにでともへやかなたるらう";
pub(super) const AFTER_JAPANESE: &str = "のをはがにでともへやかなだよね";
