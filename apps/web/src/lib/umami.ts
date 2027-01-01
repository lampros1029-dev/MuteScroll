/** Umami website ids are short hex strings. Anything else is ignored so the script is not injected. */
const UMAMI_WEBSITE_ID = /^[0-9a-f-]{8,64}$/i;

/**
 * The public website id, or undefined when Umami must stay off.
 * The cookieless cloud script is rendered only when this returns a value.
 */
export function umamiWebsiteId(value: string | undefined): string | undefined {
  const trimmed = value?.trim() ?? "";
  if (!UMAMI_WEBSITE_ID.test(trimmed)) return undefined;
  return trimmed;
}

/** All that stays of an address after its path. Everything else can name a person, a video or a sign-in. */
const CAMPAIGN_TAGS = ["utm_source", "utm_medium", "utm_campaign", "utm_content", "utm_term"];

/**
 * Inline script that runs before Umami's own. Umami sends the whole address of a page, which here can hold
 * a visitor's video link, a job, a payment or the token of a reset, verification or invitation link.
 * `beforeSend` cuts the address and the referrer down to the page and its campaign tags. A path that is not
 * shaped like one of our pages (words, at most two deep) becomes /404, because a damaged link can hold a token.
 *
 * The website id is set here and not on the script tag: if this does not run, Umami has no id and sends
 * nothing, instead of sending whole addresses. https://docs.umami.is/docs/tracker-configuration
 */
export function umamiConfigScript(websiteId: string): string {
  return `(function(){
var tags=${JSON.stringify(CAMPAIGN_TAGS)};
function clean(value,isReferrer){
  if(value==="")return "";
  try{
    if(typeof value!=="string")throw 0;
    var whole=/^[a-z][a-z0-9+.-]*:/i.test(value),url=new URL(value,"https://mutescroll.xyz"),kept=new URLSearchParams();
    if(!/^(https?|android-app):$/.test(url.protocol))throw 0;
    if(!(isReferrer&&whole))tags.forEach(function(tag){var v=url.searchParams.get(tag);if(v)kept.set(tag,v)});
    var ours=!isReferrer||!whole||/(^|\\.)mutescroll\\.xyz$/.test(url.hostname);
    var path=!ours||/^(\\/[a-z-]+){0,2}\\/?$/.test(url.pathname)?url.pathname:"/404",query=kept.toString();
    return (whole?url.protocol+"//"+url.host:"")+path+(query?"?"+query:"");
  }catch(e){return isReferrer?"":"/"}
}
window.umamiConfig={websiteId:${JSON.stringify(websiteId)},beforeSend:function(type,payload){
  var sent=Object.assign({},payload);
  if("url" in sent)sent.url=clean(sent.url,false);
  if("referrer" in sent)sent.referrer=clean(sent.referrer,true);
  return sent;
}};
})();`;
}
