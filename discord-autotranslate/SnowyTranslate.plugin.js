/**
 * @name SnowyTranslate
 * @author snowysenpai
 * @version 0.4.0
 * @description Seçtiğin kişilerin mesajlarını otomatik çevirir; kendi mesajını gönderilmeden önce çevirip kontrol etmeni sağlar (Google Translate).
 */

const NAME = "SnowyTranslate";
const ENDPOINT = "https://translate.googleapis.com/translate_a/single";
const LANGUAGES = {
    tr: "Türkçe", en: "İngilizce", de: "Almanca", fr: "Fransızca", es: "İspanyolca", it: "İtalyanca",
    pt: "Portekizce", ru: "Rusça", uk: "Ukraynaca", pl: "Lehçe", nl: "Felemenkçe", sv: "İsveççe",
    el: "Yunanca", ro: "Romence", az: "Azerbaycanca", ar: "Arapça", fa: "Farsça", iw: "İbranice",
    hi: "Hintçe", id: "Endonezce", vi: "Vietnamca", th: "Tayca", ja: "Japonca", ko: "Korece",
    "zh-CN": "Çince (basit)", "zh-TW": "Çince (geleneksel)"
};

// Çevrilmemesi gereken parçalar: kod, bağlantı, etiket, kanal, özel emoji, zaman damgası.
const PROTECTED = /```[\s\S]*?```|`[^`\n]+`|https?:\/\/[^\s<>]+|<a?:\w+:\d+>|<(?:@[!&]?|#)\d+>|<t:-?\d+(?::\w)?>|<\/[^:<>]+:\d+>|@everyone|@here|<\d+>/g;

function protect(text) {
    const tokens = [];
    const masked = text.replace(PROTECTED, match => `<${tokens.push(match) - 1}>`);
    return {masked, tokens};
}

function restore(text, tokens) {
    const used = new Set();
    const out = text.replace(/<\s*(\d+)\s*>/g, (match, i) => {
        if (tokens[i] === undefined) return match;
        used.add(Number(i));
        return tokens[i];
    });
    const lost = tokens.filter((_, i) => !used.has(i));
    return lost.length ? `${out} ${lost.join(" ")}` : out;
}

const hasLetters = text => /\p{L}/u.test(text.replace(PROTECTED, ""));

function parseResponse(body) {
    if (!body || !Array.isArray(body.sentences)) throw new Error("Beklenmeyen yanıt");
    return {
        text: body.sentences.map(s => s.trans || "").join(""),
        src: body.src || "",
        confidence: typeof body.confidence === "number" ? body.confidence : 0
    };
}

const isNewer = (id, than) => !than || BigInt(id) > BigInt(than);

// Önbellek anahtarında karşı tarafın metnini saklamamak için kısa özet (FNV-1a).
function hash(text) {
    let h = 0x811c9dc5;
    for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
    return (h >>> 0).toString(36) + text.length.toString(36);
}

// Art arda 429 geldikçe bekleme iki katına çıkar: 1, 2, 4, 8, en çok 15 dakika.
const backoff = strikes => Math.min(60000 * 2 ** (strikes - 1), 15 * 60000);

module.exports = class SnowyTranslate {
    start() {
        this.running = true;
        this.db = {myLang: "tr", contacts: {}, sent: {}, ...(BdApi.Data.load(NAME, "db") || {})};
        // Çeviriler diskte kalır; eklenti yeniden yüklenince Google'a tekrar sorulmaz.
        const saved = BdApi.Data.load(NAME, "cache") || {};
        this.cache = new Map(saved.entries || []);
        this.failed = new Map();
        this.queue = [];
        this.busy = false;
        this.pausedUntil = saved.pausedUntil || 0;
        this.strikes = saved.strikes || 0;

        const {Webpack} = BdApi;
        this.MessageStore = Webpack.getStore("MessageStore");
        this.UserStore = Webpack.getStore("UserStore");
        this.ChannelStore = Webpack.getStore("ChannelStore");
        this.SelectedChannelStore = Webpack.getStore("SelectedChannelStore");
        this.DraftStore = Webpack.getStore("DraftStore");
        this.MessageActions = Webpack.getByKeys("sendMessage", "editMessage");
        this.Dispatch = Webpack.getByKeys("dispatchToLastSubscribed", {searchExports: true});

        const missing = ["MessageStore", "UserStore", "ChannelStore", "SelectedChannelStore", "DraftStore", "MessageActions", "Dispatch"].filter(k => !this[k]);
        this.resumeLater();
        console.log(`[${NAME}] başladı; bulunamayan modül: ${missing.join(", ") || "yok"}`);

        BdApi.DOM.addStyle(NAME, `
            .bdat-translation { margin-top: 2px; padding-left: 8px; border-left: 2px solid var(--brand-500, #5865f2); color: var(--text-muted, #949ba4); white-space: pre-wrap; user-select: text; }
            .bdat-translation:empty { display: none; }
            .bdat-button { background: none; border: 0; cursor: pointer; align-self: center; padding: 0 8px; font-size: 14px; font-weight: 700; color: var(--interactive-normal, #b5bac1); }
            .bdat-button:hover { color: var(--interactive-hover, #fff); }
            .bdat-modal { display: flex; flex-direction: column; gap: 8px; color: var(--text-default, var(--text-normal, #dbdee1)); }
            .bdat-modal textarea, .bdat-modal select, .bdat-settings select { background: var(--input-background, #1e1f22); color: inherit; border: 1px solid var(--background-modifier-accent, #3f4147); border-radius: 4px; padding: 6px; font: inherit; }
            .bdat-modal textarea { resize: vertical; min-height: 70px; }
            .bdat-modal button, .bdat-settings button { background: var(--brand-500, #5865f2); color: #fff; border: 0; border-radius: 4px; padding: 6px 12px; cursor: pointer; }
            .bdat-back { color: var(--text-muted, #949ba4); white-space: pre-wrap; }
            .bdat-settings { display: flex; flex-direction: column; gap: 10px; color: var(--text-default, var(--text-normal, #dbdee1)); }
            .bdat-row { display: flex; gap: 8px; align-items: center; }
            .bdat-row span { flex: 1; }
        `);

        this.unpatchMenu = BdApi.ContextMenu.patch("user-context", (tree, props) => this.addMenuItem(tree, props));

        this.onKey = event => {
            if (!event.altKey || event.ctrlKey || event.metaKey || event.code !== "KeyT") return;
            event.preventDefault();
            this.openComposer();
        };
        document.addEventListener("keydown", this.onKey, true);

        this.observer = new MutationObserver(() => this.scheduleScan());
        this.observer.observe(document.body, {childList: true, subtree: true, characterData: true});
        this.scheduleScan();
    }

    stop() {
        this.running = false;
        this.observer?.disconnect();
        clearTimeout(this.scanTimer);
        this.scanTimer = null;
        clearTimeout(this.resumeTimer);
        this.flushCache();
        this.queue = [];
        this.unpatchMenu?.();
        document.removeEventListener("keydown", this.onKey, true);
        document.querySelectorAll(".bdat-translation, .bdat-button").forEach(n => n.remove());
        BdApi.DOM.removeStyle(NAME);
    }

    save() {
        BdApi.Data.save(NAME, "db", this.db);
    }

    // ---- Kişi veritabanı ----

    toggleContact(user) {
        const name = user.globalName || user.username;
        if (this.db.contacts[user.id]) delete this.db.contacts[user.id];
        else this.db.contacts[user.id] = {name, addedAt: Date.now()};
        this.save();
        BdApi.UI.showToast(`${name}: otomatik çeviri ${this.db.contacts[user.id] ? "açık" : "kapalı"}`, {type: "info"});
        this.scheduleScan();
    }

    addMenuItem(tree, props) {
        const user = props?.user;
        if (!user || user.id === this.UserStore.getCurrentUser()?.id) return;
        const items = [
            BdApi.ContextMenu.buildItem({type: "separator"}),
            BdApi.ContextMenu.buildItem({
                id: "bdat-toggle",
                label: this.db.contacts[user.id] ? "Otomatik çeviriyi kapat" : "Otomatik çeviriyi aç",
                action: () => this.toggleContact(user)
            })
        ];
        const children = tree.props.children;
        if (Array.isArray(children)) children.push(...items);
        else tree.props.children = [children, ...items];
    }

    // ---- Google Translate ----

    async translate(text, target, source = "auto") {
        const {masked, tokens} = protect(text);
        const query = new URLSearchParams({client: "gtx", sl: source, tl: target, dt: "t", dj: "1"});
        const response = await BdApi.Net.fetch(`${ENDPOINT}?${query}`, {
            method: "POST",
            headers: {"Content-Type": "application/x-www-form-urlencoded;charset=UTF-8"},
            body: new URLSearchParams({q: masked}).toString()
        });
        if (response.status !== 200) throw Object.assign(new Error(`Google HTTP ${response.status}`), {status: response.status});
        const result = parseResponse(await response.json());
        result.text = restore(result.text, tokens);
        return result;
    }

    // ---- Gelen mesajlar ----

    scheduleScan() {
        if (!this.running || this.scanTimer) return;
        this.scanTimer = setTimeout(() => {
            this.scanTimer = null;
            try {
                this.scanMessages();
                this.ensureButton();
            }
            catch (error) {
                console.error(`[${NAME}] tarama hatası`, error);
            }
        }, 200);
    }

    scanMessages() {
        const me = this.UserStore.getCurrentUser()?.id;
        for (const element of document.querySelectorAll('[id^="message-content-"]')) {
            const messageId = element.id.slice("message-content-".length);
            // Yanıt önizlemeleri aynı id'yi kullanır; yalnızca asıl mesaj satırını al.
            const row = element.closest('[id^="chat-messages-"]');
            if (!row || !row.id.endsWith(`-${messageId}`)) continue;
            const channelId = row.id.split("-")[2];
            const message = this.MessageStore.getMessage(channelId, messageId);
            const existing = element.parentElement.querySelector(":scope > .bdat-translation");
            const authorId = message?.author?.id;

            // Çevirip gönderdiğim mesajlar: altına yazdığım orijinali koy (mesaj sonradan düzenlenmediyse).
            if (authorId && authorId === me) {
                const record = this.db.sent[messageId];
                if (record && record.content === message.content) {
                    const node = this.noteFor(element, existing, `sent|${messageId}|${record.original}`);
                    if (!node.bdatDone) {
                        node.bdatDone = true;
                        node.textContent = record.original;
                    }
                }
                else existing?.remove();
                continue;
            }

            if (!authorId || !this.db.contacts[authorId] || !hasLetters(message.content || "")) {
                existing?.remove();
                continue;
            }

            const key = `${messageId}|${this.db.myLang}|${hash(message.content)}`;
            const cached = this.cache.get(key);
            const node = this.noteFor(element, existing, key);
            if (cached !== undefined) {
                if (!node.bdatDone) {
                    node.bdatDone = true;
                    node.textContent = cached;
                }
            }
            else this.enqueue({key, messageId, authorId, text: message.content, target: this.db.myLang});
        }
    }

    // Mesajın altındaki not satırı; anahtar değişince içi boşaltılır.
    noteFor(element, existing, key) {
        let node = existing;
        if (!node) {
            node = document.createElement("div");
            node.className = "bdat-translation";
            element.after(node);
        }
        if (node.bdatKey !== key) {
            node.bdatKey = key;
            node.bdatDone = false;
            node.textContent = "";
        }
        return node;
    }

    enqueue(job) {
        if (this.queue.some(j => j.key === job.key) || this.current === job.key) return;
        if (Date.now() - (this.failed.get(job.key) || 0) < 60000) return;
        this.queue.push(job);
        this.drain();
    }

    async drain() {
        if (this.busy) return;
        this.busy = true;
        while (this.running && this.queue.length && Date.now() >= this.pausedUntil) {
            const job = this.queue.shift();
            this.current = job.key;
            try {
                const result = await this.translate(job.text, job.target);
                const same = result.src === job.target || result.text.trim() === job.text.trim();
                this.remember(job.key, same ? "" : this.readable(result.text));
                this.strikes = 0;
                this.learnLanguage(job, result);
            }
            catch (error) {
                this.failed.set(job.key, Date.now());
                console.error(`[${NAME}] çeviri hatası`, error);
                if (error.status === 429) {
                    this.pause();
                }
            }
            this.current = null;
            this.scheduleScan();
            await new Promise(resolve => setTimeout(resolve, 250));
        }
        this.busy = false;
    }

    pause() {
        const wait = backoff(++this.strikes);
        this.pausedUntil = Date.now() + wait;
        this.queue = [];
        this.flushCache();
        this.resumeLater();
        BdApi.UI.showToast(`Google istek sınırı: çeviri ${wait / 60000} dakika duraklatıldı.`, {type: "error"});
    }

    // Duraklama bitince kendiliğinden devam et.
    resumeLater() {
        clearTimeout(this.resumeTimer);
        const wait = this.pausedUntil - Date.now();
        if (wait <= 0) return;
        this.resumeTimer = setTimeout(() => {
            this.failed.clear();
            this.drain();
            this.scheduleScan();
        }, wait + 100);
    }

    remember(key, text) {
        this.cache.set(key, text);
        while (this.cache.size > 2000) this.cache.delete(this.cache.keys().next().value);
        // Her çeviride dosyaya yazmamak için birkaç saniye biriktir.
        this.cacheTimer ||= setTimeout(() => this.flushCache(), 3000);
    }

    flushCache() {
        clearTimeout(this.cacheTimer);
        this.cacheTimer = null;
        BdApi.Data.save(NAME, "cache", {entries: [...this.cache], pausedUntil: this.pausedUntil, strikes: this.strikes});
    }

    // Kişinin dilini en yeni, yeterince uzun mesajından öğren.
    learnLanguage(job, {src, confidence}) {
        const contact = this.db.contacts[job.authorId];
        if (!contact || !LANGUAGES[src] || src === this.db.myLang || confidence < 0.5) return;
        if (job.text.replace(PROTECTED, "").trim().length < 12 || !isNewer(job.messageId, contact.langFrom)) return;
        contact.lang = src;
        contact.langFrom = job.messageId;
        this.save();
    }

    readable(text) {
        return text
            .replace(/<@!?(\d+)>/g, (m, id) => {
                const user = this.UserStore.getUser(id);
                return user ? `@${user.globalName || user.username}` : m;
            })
            .replace(/<#(\d+)>/g, (m, id) => {
                const channel = this.ChannelStore.getChannel(id);
                return channel?.name ? `#${channel.name}` : m;
            })
            .replace(/<a?(:\w+:)\d+>/g, "$1");
    }

    // ---- Giden mesaj ----

    ensureButton() {
        for (const bar of document.querySelectorAll('form [class*="channelTextArea"] [class*="buttons"]')) {
            const form = bar.closest("form");
            if (form.querySelector(".bdat-button")) continue;
            const button = document.createElement("button");
            button.type = "button";
            button.className = "bdat-button";
            button.textContent = "Çevir";
            button.title = "Mesajı göndermeden önce çevir (Alt+T)";
            button.addEventListener("click", () => this.openComposer());
            bar.prepend(button);
        }
    }

    targetFor(channelId) {
        const language = id => this.db.contacts[id]?.langOverride || this.db.contacts[id]?.lang;
        const channel = this.ChannelStore.getChannel(channelId);
        if (channel?.recipients?.length === 1) return language(channel.recipients[0]) || "en";
        const messages = this.MessageStore.getMessages(channelId)?.toArray?.() || [];
        for (let i = messages.length - 1; i >= 0; i--) {
            const found = language(messages[i].author?.id);
            if (found) return found;
        }
        return "en";
    }

    openComposer() {
        const channelId = this.SelectedChannelStore.getChannelId();
        if (!channelId) return;
        const draft = this.DraftStore.getDraft(channelId, 0) || "";
        const state = {result: "", source: draft};
        BdApi.UI.showConfirmationModal("Çevir ve gönder", BdApi.React.createElement(this.composer(), {draft, target: this.targetFor(channelId), state}), {
            confirmText: "Gönder",
            cancelText: "Vazgeç",
            onConfirm: () => this.send(channelId, state.result, draft, state.source)
        });
    }

    async send(channelId, content, draft, original = "") {
        if (!content.trim()) return BdApi.UI.showToast("Gönderilmedi: çeviri boş.", {type: "warning"});
        if (content.length > 2000) return BdApi.UI.showToast("Gönderilmedi: 2000 karakterden uzun.", {type: "warning"});
        let response;
        try {
            // Dördüncü parametre zorunlu: Discord içinden options.nonce okunuyor.
            response = await this.MessageActions.sendMessage(channelId, {content, tts: false, invalidEmojis: [], validNonShortcutEmojis: []}, true, {});
        }
        catch (error) {
            console.error(`[${NAME}] gönderme hatası`, error);
            return BdApi.UI.showToast("Gönderilemedi. Yazdığın kutuda duruyor.", {type: "error"});
        }
        this.rememberOriginal(response?.body, content, original);
        // Kutudaki taslak gönderilen metnin kaynağıysa, ancak gönderimden sonra temizle.
        if (draft && this.SelectedChannelStore.getChannelId() === channelId && this.DraftStore.getDraft(channelId, 0) === draft) {
            this.Dispatch?.dispatchToLastSubscribed("CLEAR_TEXT");
        }
    }

    rememberOriginal(message, content, original) {
        if (!original.trim() || original.trim() === content.trim()) return;
        if (!message?.id) return console.warn(`[${NAME}] mesaj kimliği alınamadı, orijinal saklanmadı`);
        this.db.sent[message.id] = {content: message.content ?? content, original};
        const ids = Object.keys(this.db.sent);
        for (const id of ids.slice(0, Math.max(0, ids.length - 1000))) delete this.db.sent[id];
        this.save();
        this.scheduleScan();
    }

    composer() {
        if (this.Composer) return this.Composer;
        const plugin = this;
        const {React} = BdApi;
        const h = React.createElement;

        this.Composer = function Composer({draft, target, state}) {
            const [source, setSource] = React.useState(draft);
            const [lang, setLang] = React.useState(target);
            const [result, setResult] = React.useState("");
            const [back, setBack] = React.useState("");
            const [status, setStatus] = React.useState("");
            const request = React.useRef(0);
            state.source = source;

            const update = value => {
                state.result = value;
                setResult(value);
            };
            // Kaynak ya da dil değişince eski çeviri gönderilemesin.
            const reset = () => {
                request.current++;
                update("");
                setBack("");
                setStatus("");
            };
            const run = async () => {
                if (!source.trim()) return;
                const id = ++request.current;
                setStatus("Çevriliyor…");
                try {
                    const translated = await plugin.translate(source, lang);
                    if (id !== request.current) return;
                    update(translated.text);
                    setStatus("");
                }
                catch (error) {
                    if (id === request.current) setStatus(`Çeviri başarısız: ${error.message}`);
                }
            };

            React.useEffect(() => {
                run();
            }, []);

            // Geri çeviri: karşı tarafın ne okuyacağını kendi dilinde kontrol et.
            React.useEffect(() => {
                setBack("");
                if (!result.trim()) return;
                let stale = false;
                const timer = setTimeout(async () => {
                    try {
                        const checked = await plugin.translate(result, plugin.db.myLang, lang);
                        if (!stale) setBack(checked.text);
                    }
                    catch (error) {
                        if (!stale) setBack(`(geri çeviri alınamadı: ${error.message})`);
                    }
                }, 700);
                return () => {
                    stale = true;
                    clearTimeout(timer);
                };
            }, [result]);

            return h("div", {className: "bdat-modal"},
                h("textarea", {value: source, placeholder: "Mesajın", autoFocus: true, onChange: e => { setSource(e.target.value); reset(); }}),
                h("div", {className: "bdat-row"},
                    h("select", {value: lang, onChange: e => { setLang(e.target.value); reset(); }},
                        Object.entries(LANGUAGES).map(([code, label]) => h("option", {key: code, value: code}, label))),
                    h("button", {type: "button", onClick: run}, "Çevir"),
                    h("span", null, status)),
                h("textarea", {value: result, placeholder: "Gönderilecek çeviri (düzenleyebilirsin)", onChange: e => { request.current++; setStatus(""); update(e.target.value); }}),
                h("div", {className: "bdat-back"}, back ? `Geri çeviri: ${back}` : ""));
        };
        return this.Composer;
    }

    // ---- Ayarlar ----

    getSettingsPanel() {
        const plugin = this;
        const {React} = BdApi;
        const h = React.createElement;
        const options = Object.entries(LANGUAGES).map(([code, label]) => h("option", {key: code, value: code}, label));

        return h(function Settings() {
            const [, refresh] = React.useReducer(n => n + 1, 0);
            const commit = () => {
                plugin.save();
                plugin.scheduleScan();
                refresh();
            };
            const contacts = Object.entries(plugin.db.contacts);

            return h("div", {className: "bdat-settings"},
                h("div", {className: "bdat-row"},
                    h("span", null, "Benim dilim"),
                    h("select", {value: plugin.db.myLang, onChange: e => { plugin.db.myLang = e.target.value; commit(); }}, options)),
                h("strong", null, "Otomatik çevrilen kişiler"),
                contacts.length === 0 && h("div", null, "Henüz kimse yok. Bir kişiye sağ tıklayıp “Otomatik çeviriyi aç” de."),
                contacts.map(([id, contact]) => h("div", {className: "bdat-row", key: id},
                    h("span", null, contact.name),
                    h("select", {value: contact.langOverride || "", onChange: e => { contact.langOverride = e.target.value || undefined; commit(); }},
                        h("option", {value: ""}, `Otomatik (${LANGUAGES[contact.lang] || "henüz bilinmiyor"})`),
                        options),
                    h("button", {type: "button", onClick: () => { delete plugin.db.contacts[id]; commit(); }}, "Kaldır"))));
        });
    }
};

module.exports.internals = {protect, restore, hasLetters, parseResponse, isNewer, hash, backoff};
