// ツールバーのアイコンを押したら、YouTube のタブで「今の時刻の盤面を読み取ってシミュレータで開く」。
// 拡張機能を入れる前から開いていたタブにはまだ content script が無いので、そのときはここで入れてから始める。
chrome.action.onClicked.addListener(async tab => {
    if (!tab.id || !/^https:\/\/www\.youtube\.com\//.test(tab.url || '')) return;
    try {
        await chrome.tabs.sendMessage(tab.id, {type: 'capture'});
    } catch {
        await chrome.scripting.executeScript({target: {tabId: tab.id}, files: ['atlas.js', 'content.js']});
        await chrome.tabs.sendMessage(tab.id, {type: 'capture'});
    }
});

// 読み取りが終わったら、シミュレータを YouTube のタブの隣に開く
chrome.runtime.onMessage.addListener((msg, sender) => {
    if (msg && msg.type === 'open' && /^https:\/\/selmtoe\.github\.io\/Tetris_Simulator\//.test(msg.url)) {
        const tab = sender.tab;
        chrome.tabs.create({url: msg.url, index: tab ? tab.index + 1 : undefined, openerTabId: tab ? tab.id : undefined});
    }
});
