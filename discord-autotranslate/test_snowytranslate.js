// Çalıştırma: node test_snowytranslate.js         (ağ yok)
//             node test_snowytranslate.js --live  (Google'a örnek bir cümle yollar)
const assert = require("node:assert/strict");

const store = {};
const live = process.argv.includes("--live");
let reply = {sentences: [{trans: "Merhaba "}, {trans: "<0>"}], src: "en", confidence: 0.9};
let sent;
global.BdApi = {
    Data: {load: (n, k) => store[`${n}.${k}`], save: (n, k, v) => { store[`${n}.${k}`] = structuredClone(v); }},
    UI: {showToast() {}},
    Net: {fetch: live ? fetch : async (url, options) => { sent = {url, options}; return {status: 200, json: async () => reply}; }}
};

const Plugin = require("./SnowyTranslate.plugin.js");
const {protect, restore, hasLetters, parseResponse, isNewer, hash, backoff, inScript} = Plugin.internals;

(async () => {
    const plugin = new Plugin();
    plugin.db = {myLang: "tr", contacts: {}, sent: {}};

    if (live) {
        const text = "Good morning <@123456789>, see https://example.com/a?b=1&c=2 :)\nUse `npm test` please <:wave:987654321>";
        const out = await plugin.translate(text, "tr");
        console.log(out);
        for (const part of ["<@123456789>", "https://example.com/a?b=1&c=2", "`npm test`", "<:wave:987654321>"]) assert.ok(out.text.includes(part), part);
        console.log("canlı test geçti");
        return;
    }

    // koruma: gidiş-dönüş aynı metni verir
    const original = "hi <@!42> <#7> <a:x:1> `a b` ```\ncode\n``` https://x.y/z @everyone <3> end";
    const {masked, tokens} = protect(original);
    assert.ok(!/https|everyone|code/.test(masked));
    assert.equal(restore(masked, tokens), original);
    assert.equal(restore("a < 0 > b", ["<@1>"]), "a <@1> b");
    assert.equal(restore("kayıp", ["<@1>"]), "kayıp <@1>");

    assert.equal(hasLetters("https://a.b <@1> 123 :)"), false);
    assert.equal(hasLetters("selam"), true);
    assert.equal(parseResponse(reply).text, "Merhaba <0>");
    assert.throws(() => parseResponse({}));
    assert.equal(isNewer("1100000000000000002", "1100000000000000001"), true);
    assert.equal(isNewer("1", "2"), false);

    // istek: metin tek kez kodlanır
    const out = await plugin.translate("a&b %20 <@5>", "tr");
    assert.equal(new URLSearchParams(sent.options.body).get("q"), "a&b %20 <0>");
    assert.equal(out.text, "Merhaba <@5>");

    // kişi veritabanı
    plugin.scheduleScan = () => {};
    plugin.toggleContact({id: "5", username: "ali"});
    assert.equal(store["SnowyTranslate.db"].contacts["5"].name, "ali");

    // dil öğrenme: eski mesaj yeniyi ezmez, kısa mesaj sayılmaz
    const job = (messageId, text) => ({authorId: "5", messageId, text});
    plugin.learnLanguage(job("20", "this is a long sentence"), {src: "en", confidence: 1});
    plugin.learnLanguage(job("10", "das ist ein langer Satz"), {src: "de", confidence: 1});
    plugin.learnLanguage(job("30", "ok"), {src: "de", confidence: 1});
    assert.equal(plugin.db.contacts["5"].lang, "en");

    // hedef dil: DM'de karşı tarafın dili, elle seçim önceliklidir
    plugin.ChannelStore = {getChannel: () => ({recipients: ["5"]})};
    assert.equal(plugin.targetFor("c"), "en");
    plugin.db.contacts["5"].langOverride = "ja";
    assert.equal(plugin.targetFor("c"), "ja");

    plugin.toggleContact({id: "5", username: "ali"});
    assert.deepEqual(store["SnowyTranslate.db"].contacts, {});

    // gönderme: taslak yalnızca başarılı gönderimden sonra silinir
    let cleared = 0;
    plugin.SelectedChannelStore = {getChannelId: () => "c"};
    plugin.DraftStore = {getDraft: () => "taslak"};
    plugin.Dispatch = {dispatchToLastSubscribed: () => cleared++};
    // Discord'un işlevi gibi: dördüncü parametre yoksa çöker
    plugin.MessageActions = {sendMessage: async (...args) => args[3].nonce};
    await plugin.send("c", "こんにちは", "taslak");
    assert.equal(cleared, 1);

    // gönderilen mesajın orijinali kimliğiyle saklanır
    plugin.MessageActions = {sendMessage: async () => ({ok: true, body: {id: "1579000000000000001", content: "こんにちは"}})};
    await plugin.send("c", "こんにちは", "", "selam");
    assert.deepEqual(store["SnowyTranslate.db"].sent["1579000000000000001"], {content: "こんにちは", original: "selam"});
    for (let i = 0; i < 1005; i++) plugin.rememberOriginal({id: `15790000000001${String(i).padStart(5, "0")}`}, "x", "y");
    assert.equal(Object.keys(plugin.db.sent).length, 1000);
    assert.equal(plugin.db.sent["1579000000000000001"], undefined);

    // yanıt: seçenekler iletilir, yalnızca başarılı gönderimde yanıt çubuğu kapanır
    const pending = {message: {id: "77"}};
    let usedOptions, closed = 0;
    plugin.PendingReplyStore = {getPendingReply: () => pending};
    plugin.deleteReply = () => closed++;
    plugin.MessageActions = {
        getSendMessageOptionsForReply: r => ({messageReference: {message_id: r.message.id}}),
        sendMessage: async (...args) => { usedOptions = args[3]; return {body: {id: "1579000000000000002"}}; }
    };
    await plugin.send("c", "はい", "", "evet", pending);
    assert.equal(usedOptions.messageReference.message_id, "77");
    assert.equal(closed, 1);
    await plugin.send("c", "はい", "", "evet");
    assert.deepEqual(usedOptions, {});
    assert.equal(closed, 1);

    plugin.MessageActions = {sendMessage: async () => { throw new TypeError("olmadı"); }};
    const logError = console.error;
    console.error = () => {};
    await plugin.send("c", "こんにちは", "taslak");
    console.error = logError;
    assert.equal(cleared, 1);

    // önbellek diske yazılır ve geri okunur; metin değişince anahtar değişir
    assert.notEqual(hash("hello"), hash("hello!"));
    assert.deepEqual([1, 2, 3, 10].map(backoff), [60000, 120000, 240000, 900000]);
    plugin.cache = new Map();
    plugin.pausedUntil = 0;
    plugin.strikes = 0;
    plugin.remember("1|tr|x", "merhaba");
    plugin.flushCache();
    assert.deepEqual(store["SnowyTranslate.cache"].entries, [["1|tr|x", "merhaba"]]);

    // Google Cloud: anahtar başlıkta, korunan parçalar geri gelir, karakter sayılır
    plugin.db = {myLang: "tr", contacts: {}, sent: {}, apiKey: "test-anahtari", limit: 20};
    reply = {data: {translations: [{translatedText: "Merhaba <0>", detectedSourceLanguage: "en"}]}};
    const cloud = await plugin.translate("Hello <@5>", "tr");
    assert.equal(cloud.text, "Merhaba <@5>");
    assert.equal(cloud.src, "en");
    assert.equal(sent.options.headers["X-goog-api-key"], "test-anahtari");
    assert.ok(!sent.url.includes("test-anahtari"));
    assert.deepEqual(JSON.parse(sent.options.body), {q: ["Hello <0>"], target: "tr", format: "text"});
    assert.equal(plugin.db.usage.chars, 9);
    // sınır aşılacaksa istek hiç gitmez
    sent = undefined;
    await assert.rejects(plugin.translate("this is far too long", "tr"), {status: "limit"});
    assert.equal(sent, undefined);
    // Google hata dönerse sayaç geri alınır ve mesajı iletilir
    reply = {error: {message: "API key not valid."}};
    await assert.rejects(plugin.translate("hi", "tr"), /API key not valid/);
    assert.equal(plugin.db.usage.chars, 9);

    // Azure: Google anahtarından önceliklidir, dil kodları iki yönde çevrilir
    plugin.db = {myLang: "tr", contacts: {}, sent: {}, apiKey: "g", azureKey: "test-azure", azureRegion: "westeurope", azureLimit: 20};
    reply = [{detectedLanguage: {language: "zh-Hans", score: 0.8}, translations: [{text: "Merhaba <0>", to: "tr"}]}];
    const azure = await plugin.translate("Hello <@5>", "tr");
    assert.deepEqual(azure, {text: "Merhaba <@5>", src: "zh-CN", confidence: 0.8});
    assert.ok(sent.url.startsWith("https://api.cognitive.microsofttranslator.com/translate?"));
    assert.ok(!sent.url.includes("test-azure") && !sent.url.includes("from="));
    assert.equal(sent.options.headers["Ocp-Apim-Subscription-Key"], "test-azure");
    assert.equal(sent.options.headers["Ocp-Apim-Subscription-Region"], "westeurope");
    assert.deepEqual(JSON.parse(sent.options.body), [{Text: "Hello <0>"}]);
    assert.equal(plugin.db.azureUsage.chars, 9);
    await plugin.translate("hi", "iw", "zh-TW");
    const query = new URL(sent.url).searchParams;
    assert.deepEqual([query.get("to"), query.get("from")], ["he", "zh-Hant"]);
    sent = undefined;
    await assert.rejects(plugin.translate("this is far too long", "tr"), {status: "limit"});
    assert.equal(sent, undefined);
    reply = {error: {code: 401000, message: "Invalid credentials."}};
    await assert.rejects(plugin.translate("hi", "tr"), /Invalid credentials/);
    assert.equal(plugin.db.azureUsage.chars, 11);

    // Gemini: yalnızca giden çeviride, anahtar başlıkta, korunan parçalar geri gelir
    plugin.db = {myLang: "tr", contacts: {}, sent: {}, geminiKey: "test-gemini"};
    reply = {candidates: [{finishReason: "STOP", content: {parts: [{text: "楽しんでね <0>\n"}]}}]};
    const gemini = await plugin.translateOutgoing("İyi eğlenceler <@5>", "ja", "samimi");
    assert.equal(gemini.text, "楽しんでね <@5>");
    assert.ok(sent.url.endsWith("/models/gemini-3.5-flash-lite:generateContent"));
    assert.equal(sent.options.headers["x-goog-api-key"], "test-gemini");
    const body = JSON.parse(sent.options.body);
    assert.equal(body.contents[0].parts[0].text, "İyi eğlenceler <0>");
    assert.ok(body.systemInstruction.parts[0].text.includes("Japanese"));
    // gelen mesajlar Gemini'ye gitmez
    reply = {sentences: [{trans: "yedek"}], src: "en"};
    await plugin.translate("hello", "tr");
    assert.ok(sent.url.startsWith("https://translate.googleapis.com/"));
    // Gemini olmazsa yedeğe düşer
    const realFetch = BdApi.Net.fetch;
    BdApi.Net.fetch = async url => url.includes("generativelanguage")
        ? {status: 429, json: async () => ({error: {message: "quota"}})}
        : {status: 200, json: async () => reply};
    console.error = () => {};
    const fallback = await plugin.translateOutgoing("selam", "ja", "kibar");
    console.error = logError;
    BdApi.Net.fetch = realFetch;
    assert.equal(fallback.text, "yedek");
    assert.match(fallback.note, /kota doldu/);

    // forum gönderisi: kanal, seçili kanaldan değil yazı kutusundan alınır
    const form = {};
    BdApi.ReactUtils = {getInternalInstance: () => ({memoizedProps: {}, return: {memoizedProps: {channel: {id: "konu"}}}})};
    assert.equal(plugin.channelOf(form), "konu");
    assert.equal(plugin.channelOf(null), null);
    let asked, modalChannel;
    plugin.SelectedChannelStore = {getChannelId: () => "forum"};
    plugin.DraftStore = {getDraft: id => (asked = id, "taslak")};
    plugin.PendingReplyStore = {getPendingReply: () => undefined};
    plugin.targetFor = id => (modalChannel = id, "ja");
    plugin.composer = () => null;
    BdApi.React = {createElement: () => null};
    BdApi.UI.showConfirmationModal = () => {};
    plugin.openComposer(form);
    assert.deepEqual([asked, modalChannel], ["konu", "konu"]);
    // konu gönderildikten sonra kendi taslağı temizlenir
    global.document = {querySelectorAll: () => [{closest: () => form}]};
    plugin.MessageActions = {sendMessage: async () => ({body: {id: "1579000000000000009"}})};
    const before = cleared;
    await plugin.send("konu", "はい", "taslak");
    assert.equal(cleared, before + 1);
    delete global.document;

    // yanlış dil yakalanır (Japonca istenip Korece gelmesi gibi)
    assert.equal(inScript("1주차만 넘기면 돼, 그 다음부터는", "ja"), false);
    assert.equal(inScript("最初の週が大事だよ <@5>", "ja"), true);
    assert.equal(inScript("League of Legendsやろう", "ja"), true);
    assert.equal(inScript("sure, let's play", "ja"), false);
    assert.equal(inScript("1주차만 넘기면 돼", "ko"), true);
    assert.equal(inScript("Yarın görüşürüz", "tr"), true);
    assert.equal(inScript("また明日", "en"), false);
    assert.equal(inScript("👍 123 https://x.y", "ja"), true);

    // Gemini yanlış dilde yazarsa bir kez daha denenir, sonra yedek çeviriye düşülür
    const outgoing = new Plugin();
    outgoing.db = {geminiKey: "test"};
    outgoing.translate = async () => ({text: "こんにちは"});
    let answers = ["안녕하세요", "やあ"], calls = 0;
    outgoing.geminiRequest = async () => answers[calls++];
    assert.deepEqual(await outgoing.translateOutgoing("selam", "ja", "samimi"), {text: "やあ", note: "Gemini ile çevrildi"});
    assert.equal(calls, 2);
    answers = ["안녕", "안녕"];
    calls = 0;
    const keepError = console.error;
    console.error = () => {};
    const backup = await outgoing.translateOutgoing("selam", "ja", "samimi");
    console.error = keepError;
    assert.equal(backup.text, "こんにちは");
    assert.match(backup.note, /yanlış dilde/);
    assert.equal(calls, 2);
    // "Normal" seçilince Gemini'ye hiç gidilmez
    calls = 0;
    assert.deepEqual(await outgoing.translateOutgoing("selam", "ja", "samimi", "normal"), {text: "こんにちは", note: "Google ile çevrildi"});
    assert.equal(calls, 0);

    console.log("tüm testler geçti");
})();
