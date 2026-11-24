// ツールバーのアイコンを押したら、YouTube のタブで今の時刻の盤面を読み取り、シミュレータを隣のタブに開く。
// content script が無い・古い版が切れて残っているタブ（入れる前や更新前から開いていたタブ）には、ここで入れ直す。
const SIMULATOR = /^https:\/\/selmtoe\.github\.io\/Tetris_Simulator\//;

async function capture(tab) {
    try {
        return await chrome.tabs.sendMessage(tab.id, {type: 'capture'});
    } catch (error) {
        if (!/Receiving end does not exist|Could not establish connection/i.test(String(error && error.message))) throw error;
        await chrome.scripting.executeScript({target: {tabId: tab.id}, files: ['atlas.js', 'content.js']});
        return await chrome.tabs.sendMessage(tab.id, {type: 'capture'});
    }
}

chrome.action.onClicked.addListener(async tab => {
    if (!tab.id || !/^https:\/\/www\.youtube\.com\//.test(tab.url || '')) return;
    const answer = await capture(tab);
    if (answer && answer.url && SIMULATOR.test(answer.url)) {
        await chrome.tabs.create({url: answer.url, index: tab.index + 1, openerTabId: tab.id});
    }
});
