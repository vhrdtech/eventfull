// Renders the page named by <html data-page>; links between the pages at the top.
const PAGE = { ...PAGES_LANES, ...(typeof PAGES_MORE === 'undefined' ? {} : PAGES_MORE) };
const NAV = [['index', 'Pictures and questions'], ['buses', 'Buses and packets'], ['signals', 'Signals'], ['notes', 'Notes, jobs, links'], ['empty', 'No data'], ['dense', 'Dense and overlapping'], ['heads', 'Heads'], ['ruler', 'Ruler, transport'], ['rules', 'Placement and time'], ['today', 'Today']];
const here = document.documentElement.dataset.page;
document.body.innerHTML = `<div class="cap nav" style="margin-bottom:12px">${NAV.map(([p, t]) => `<a style="color:var(--${p === here ? 'ink' : 'ink3'});margin-right:16px" href="${p}.html${light ? '?light' : ''}">${t}</a>`).join('')}<a style="color:var(--ink3)" href="${light ? '?' : '?light'}">${light ? 'dark' : 'light'}</a></div>` + PAGE[here]();
document.fonts.ready.then(place);
