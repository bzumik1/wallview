var B=globalThis,K=B.ShadowRoot&&(B.ShadyCSS===void 0||B.ShadyCSS.nativeShadow)&&"adoptedStyleSheets"in Document.prototype&&"replace"in CSSStyleSheet.prototype,ft=Symbol(),Vt=new WeakMap,z=class{constructor(t,e,i){if(this._$cssResult$=!0,i!==ft)throw Error("CSSResult is not constructable. Use `unsafeCSS` or `css` instead.");this.cssText=t,this.t=e}get styleSheet(){let t=this.o,e=this.t;if(K&&t===void 0){let i=e!==void 0&&e.length===1;i&&(t=Vt.get(e)),t===void 0&&((this.o=t=new CSSStyleSheet).replaceSync(this.cssText),i&&Vt.set(e,t))}return t}toString(){return this.cssText}},Y=n=>new z(typeof n=="string"?n:n+"",void 0,ft),_=(n,...t)=>{let e=n.length===1?n[0]:t.reduce((i,s,r)=>i+(o=>{if(o._$cssResult$===!0)return o.cssText;if(typeof o=="number")return o;throw Error("Value passed to 'css' function must be a 'css' function result: "+o+". Use 'unsafeCSS' to pass non-literal values, but take care to ensure page security.")})(s)+n[r+1],n[0]);return new z(e,n,ft)},It=(n,t)=>{if(K)n.adoptedStyleSheets=t.map(e=>e instanceof CSSStyleSheet?e:e.styleSheet);else for(let e of t){let i=document.createElement("style"),s=B.litNonce;s!==void 0&&i.setAttribute("nonce",s),i.textContent=e.cssText,n.appendChild(i)}},vt=K?n=>n:n=>n instanceof CSSStyleSheet?(t=>{let e="";for(let i of t.cssRules)e+=i.cssText;return Y(e)})(n):n;var{is:Oe,defineProperty:De,getOwnPropertyDescriptor:ze,getOwnPropertyNames:Ue,getOwnPropertySymbols:Ve,getPrototypeOf:Ie}=Object,J=globalThis,Wt=J.trustedTypes,We=Wt?Wt.emptyScript:"",Fe=J.reactiveElementPolyfillSupport,U=(n,t)=>n,wt={toAttribute(n,t){switch(t){case Boolean:n=n?We:null;break;case Object:case Array:n=n==null?n:JSON.stringify(n)}return n},fromAttribute(n,t){let e=n;switch(t){case Boolean:e=n!==null;break;case Number:e=n===null?null:Number(n);break;case Object:case Array:try{e=JSON.parse(n)}catch{e=null}}return e}},qt=(n,t)=>!Oe(n,t),Ft={attribute:!0,type:String,converter:wt,reflect:!1,useDefault:!1,hasChanged:qt};Symbol.metadata??=Symbol("metadata"),J.litPropertyMetadata??=new WeakMap;var S=class extends HTMLElement{static addInitializer(t){this._$Ei(),(this.l??=[]).push(t)}static get observedAttributes(){return this.finalize(),this._$Eh&&[...this._$Eh.keys()]}static createProperty(t,e=Ft){if(e.state&&(e.attribute=!1),this._$Ei(),this.prototype.hasOwnProperty(t)&&((e=Object.create(e)).wrapped=!0),this.elementProperties.set(t,e),!e.noAccessor){let i=Symbol(),s=this.getPropertyDescriptor(t,i,e);s!==void 0&&De(this.prototype,t,s)}}static getPropertyDescriptor(t,e,i){let{get:s,set:r}=ze(this.prototype,t)??{get(){return this[e]},set(o){this[e]=o}};return{get:s,set(o){let l=s?.call(this);r?.call(this,o),this.requestUpdate(t,l,i)},configurable:!0,enumerable:!0}}static getPropertyOptions(t){return this.elementProperties.get(t)??Ft}static _$Ei(){if(this.hasOwnProperty(U("elementProperties")))return;let t=Ie(this);t.finalize(),t.l!==void 0&&(this.l=[...t.l]),this.elementProperties=new Map(t.elementProperties)}static finalize(){if(this.hasOwnProperty(U("finalized")))return;if(this.finalized=!0,this._$Ei(),this.hasOwnProperty(U("properties"))){let e=this.properties,i=[...Ue(e),...Ve(e)];for(let s of i)this.createProperty(s,e[s])}let t=this[Symbol.metadata];if(t!==null){let e=litPropertyMetadata.get(t);if(e!==void 0)for(let[i,s]of e)this.elementProperties.set(i,s)}this._$Eh=new Map;for(let[e,i]of this.elementProperties){let s=this._$Eu(e,i);s!==void 0&&this._$Eh.set(s,e)}this.elementStyles=this.finalizeStyles(this.styles)}static finalizeStyles(t){let e=[];if(Array.isArray(t)){let i=new Set(t.flat(1/0).reverse());for(let s of i)e.unshift(vt(s))}else t!==void 0&&e.push(vt(t));return e}static _$Eu(t,e){let i=e.attribute;return i===!1?void 0:typeof i=="string"?i:typeof t=="string"?t.toLowerCase():void 0}constructor(){super(),this._$Ep=void 0,this.isUpdatePending=!1,this.hasUpdated=!1,this._$Em=null,this._$Ev()}_$Ev(){this._$ES=new Promise(t=>this.enableUpdating=t),this._$AL=new Map,this._$E_(),this.requestUpdate(),this.constructor.l?.forEach(t=>t(this))}addController(t){(this._$EO??=new Set).add(t),this.renderRoot!==void 0&&this.isConnected&&t.hostConnected?.()}removeController(t){this._$EO?.delete(t)}_$E_(){let t=new Map,e=this.constructor.elementProperties;for(let i of e.keys())this.hasOwnProperty(i)&&(t.set(i,this[i]),delete this[i]);t.size>0&&(this._$Ep=t)}createRenderRoot(){let t=this.shadowRoot??this.attachShadow(this.constructor.shadowRootOptions);return It(t,this.constructor.elementStyles),t}connectedCallback(){this.renderRoot??=this.createRenderRoot(),this.enableUpdating(!0),this._$EO?.forEach(t=>t.hostConnected?.())}enableUpdating(t){}disconnectedCallback(){this._$EO?.forEach(t=>t.hostDisconnected?.())}attributeChangedCallback(t,e,i){this._$AK(t,i)}_$ET(t,e){let i=this.constructor.elementProperties.get(t),s=this.constructor._$Eu(t,i);if(s!==void 0&&i.reflect===!0){let r=(i.converter?.toAttribute!==void 0?i.converter:wt).toAttribute(e,i.type);this._$Em=t,r==null?this.removeAttribute(s):this.setAttribute(s,r),this._$Em=null}}_$AK(t,e){let i=this.constructor,s=i._$Eh.get(t);if(s!==void 0&&this._$Em!==s){let r=i.getPropertyOptions(s),o=typeof r.converter=="function"?{fromAttribute:r.converter}:r.converter?.fromAttribute!==void 0?r.converter:wt;this._$Em=s;let l=o.fromAttribute(e,r.type);this[s]=l??this._$Ej?.get(s)??l,this._$Em=null}}requestUpdate(t,e,i,s=!1,r){if(t!==void 0){let o=this.constructor;if(s===!1&&(r=this[t]),i??=o.getPropertyOptions(t),!((i.hasChanged??qt)(r,e)||i.useDefault&&i.reflect&&r===this._$Ej?.get(t)&&!this.hasAttribute(o._$Eu(t,i))))return;this.C(t,e,i)}this.isUpdatePending===!1&&(this._$ES=this._$EP())}C(t,e,{useDefault:i,reflect:s,wrapped:r},o){i&&!(this._$Ej??=new Map).has(t)&&(this._$Ej.set(t,o??e??this[t]),r!==!0||o!==void 0)||(this._$AL.has(t)||(this.hasUpdated||i||(e=void 0),this._$AL.set(t,e)),s===!0&&this._$Em!==t&&(this._$Eq??=new Set).add(t))}async _$EP(){this.isUpdatePending=!0;try{await this._$ES}catch(e){Promise.reject(e)}let t=this.scheduleUpdate();return t!=null&&await t,!this.isUpdatePending}scheduleUpdate(){return this.performUpdate()}performUpdate(){if(!this.isUpdatePending)return;if(!this.hasUpdated){if(this.renderRoot??=this.createRenderRoot(),this._$Ep){for(let[s,r]of this._$Ep)this[s]=r;this._$Ep=void 0}let i=this.constructor.elementProperties;if(i.size>0)for(let[s,r]of i){let{wrapped:o}=r,l=this[s];o!==!0||this._$AL.has(s)||l===void 0||this.C(s,void 0,r,l)}}let t=!1,e=this._$AL;try{t=this.shouldUpdate(e),t?(this.willUpdate(e),this._$EO?.forEach(i=>i.hostUpdate?.()),this.update(e)):this._$EM()}catch(i){throw t=!1,this._$EM(),i}t&&this._$AE(e)}willUpdate(t){}_$AE(t){this._$EO?.forEach(e=>e.hostUpdated?.()),this.hasUpdated||(this.hasUpdated=!0,this.firstUpdated(t)),this.updated(t)}_$EM(){this._$AL=new Map,this.isUpdatePending=!1}get updateComplete(){return this.getUpdateComplete()}getUpdateComplete(){return this._$ES}shouldUpdate(t){return!0}update(t){this._$Eq&&=this._$Eq.forEach(e=>this._$ET(e,this[e])),this._$EM()}updated(t){}firstUpdated(t){}};S.elementStyles=[],S.shadowRootOptions={mode:"open"},S[U("elementProperties")]=new Map,S[U("finalized")]=new Map,Fe?.({ReactiveElement:S}),(J.reactiveElementVersions??=[]).push("2.1.2");var Et=globalThis,jt=n=>n,Z=Et.trustedTypes,Gt=Z?Z.createPolicy("lit-html",{createHTML:n=>n}):void 0,Xt="$lit$",E=`lit$${Math.random().toFixed(9).slice(2)}$`,Qt="?"+E,qe=`<${Qt}>`,C=document,I=()=>C.createComment(""),W=n=>n===null||typeof n!="object"&&typeof n!="function",At=Array.isArray,je=n=>At(n)||typeof n?.[Symbol.iterator]=="function",yt=`[ 	
\f\r]`,V=/<(?:(!--|\/[^a-zA-Z])|(\/?[a-zA-Z][^>\s]*)|(\/?$))/g,Bt=/-->/g,Kt=/>/g,A=RegExp(`>|${yt}(?:([^\\s"'>=/]+)(${yt}*=${yt}*(?:[^ 	
\f\r"'\`<>=]|("|')|))|$)`,"g"),Yt=/'/g,Jt=/"/g,te=/^(?:script|style|textarea|title)$/i,Mt=n=>(t,...e)=>({_$litType$:n,strings:t,values:e}),h=Mt(1),ee=Mt(2),Ui=Mt(3),T=Symbol.for("lit-noChange"),g=Symbol.for("lit-nothing"),Zt=new WeakMap,M=C.createTreeWalker(C,129);function ie(n,t){if(!At(n)||!n.hasOwnProperty("raw"))throw Error("invalid template strings array");return Gt!==void 0?Gt.createHTML(t):t}var Ge=(n,t)=>{let e=n.length-1,i=[],s,r=t===2?"<svg>":t===3?"<math>":"",o=V;for(let l=0;l<e;l++){let a=n[l],d,p,c=-1,m=0;for(;m<a.length&&(o.lastIndex=m,p=o.exec(a),p!==null);)m=o.lastIndex,o===V?p[1]==="!--"?o=Bt:p[1]!==void 0?o=Kt:p[2]!==void 0?(te.test(p[2])&&(s=RegExp("</"+p[2],"g")),o=A):p[3]!==void 0&&(o=A):o===A?p[0]===">"?(o=s??V,c=-1):p[1]===void 0?c=-2:(c=o.lastIndex-p[2].length,d=p[1],o=p[3]===void 0?A:p[3]==='"'?Jt:Yt):o===Jt||o===Yt?o=A:o===Bt||o===Kt?o=V:(o=A,s=void 0);let u=o===A&&n[l+1].startsWith("/>")?" ":"";r+=o===V?a+qe:c>=0?(i.push(d),a.slice(0,c)+Xt+a.slice(c)+E+u):a+E+(c===-2?l:u)}return[ie(n,r+(n[e]||"<?>")+(t===2?"</svg>":t===3?"</math>":"")),i]},F=class n{constructor({strings:t,_$litType$:e},i){let s;this.parts=[];let r=0,o=0,l=t.length-1,a=this.parts,[d,p]=Ge(t,e);if(this.el=n.createElement(d,i),M.currentNode=this.el.content,e===2||e===3){let c=this.el.content.firstChild;c.replaceWith(...c.childNodes)}for(;(s=M.nextNode())!==null&&a.length<l;){if(s.nodeType===1){if(s.hasAttributes())for(let c of s.getAttributeNames())if(c.endsWith(Xt)){let m=p[o++],u=s.getAttribute(c).split(E),y=/([.?@])?(.*)/.exec(m);a.push({type:1,index:r,name:y[2],strings:u,ctor:y[1]==="."?_t:y[1]==="?"?xt:y[1]==="@"?$t:R}),s.removeAttribute(c)}else c.startsWith(E)&&(a.push({type:6,index:r}),s.removeAttribute(c));if(te.test(s.tagName)){let c=s.textContent.split(E),m=c.length-1;if(m>0){s.textContent=Z?Z.emptyScript:"";for(let u=0;u<m;u++)s.append(c[u],I()),M.nextNode(),a.push({type:2,index:++r});s.append(c[m],I())}}}else if(s.nodeType===8)if(s.data===Qt)a.push({type:2,index:r});else{let c=-1;for(;(c=s.data.indexOf(E,c+1))!==-1;)a.push({type:7,index:r}),c+=E.length-1}r++}}static createElement(t,e){let i=C.createElement("template");return i.innerHTML=t,i}};function L(n,t,e=n,i){if(t===T)return t;let s=i!==void 0?e._$Co?.[i]:e._$Cl,r=W(t)?void 0:t._$litDirective$;return s?.constructor!==r&&(s?._$AO?.(!1),r===void 0?s=void 0:(s=new r(n),s._$AT(n,e,i)),i!==void 0?(e._$Co??=[])[i]=s:e._$Cl=s),s!==void 0&&(t=L(n,s._$AS(n,t.values),s,i)),t}var bt=class{constructor(t,e){this._$AV=[],this._$AN=void 0,this._$AD=t,this._$AM=e}get parentNode(){return this._$AM.parentNode}get _$AU(){return this._$AM._$AU}u(t){let{el:{content:e},parts:i}=this._$AD,s=(t?.creationScope??C).importNode(e,!0);M.currentNode=s;let r=M.nextNode(),o=0,l=0,a=i[0];for(;a!==void 0;){if(o===a.index){let d;a.type===2?d=new q(r,r.nextSibling,this,t):a.type===1?d=new a.ctor(r,a.name,a.strings,this,t):a.type===6&&(d=new St(r,this,t)),this._$AV.push(d),a=i[++l]}o!==a?.index&&(r=M.nextNode(),o++)}return M.currentNode=C,s}p(t){let e=0;for(let i of this._$AV)i!==void 0&&(i.strings!==void 0?(i._$AI(t,i,e),e+=i.strings.length-2):i._$AI(t[e])),e++}},q=class n{get _$AU(){return this._$AM?._$AU??this._$Cv}constructor(t,e,i,s){this.type=2,this._$AH=g,this._$AN=void 0,this._$AA=t,this._$AB=e,this._$AM=i,this.options=s,this._$Cv=s?.isConnected??!0}get parentNode(){let t=this._$AA.parentNode,e=this._$AM;return e!==void 0&&t?.nodeType===11&&(t=e.parentNode),t}get startNode(){return this._$AA}get endNode(){return this._$AB}_$AI(t,e=this){t=L(this,t,e),W(t)?t===g||t==null||t===""?(this._$AH!==g&&this._$AR(),this._$AH=g):t!==this._$AH&&t!==T&&this._(t):t._$litType$!==void 0?this.$(t):t.nodeType!==void 0?this.T(t):je(t)?this.k(t):this._(t)}O(t){return this._$AA.parentNode.insertBefore(t,this._$AB)}T(t){this._$AH!==t&&(this._$AR(),this._$AH=this.O(t))}_(t){this._$AH!==g&&W(this._$AH)?this._$AA.nextSibling.data=t:this.T(C.createTextNode(t)),this._$AH=t}$(t){let{values:e,_$litType$:i}=t,s=typeof i=="number"?this._$AC(t):(i.el===void 0&&(i.el=F.createElement(ie(i.h,i.h[0]),this.options)),i);if(this._$AH?._$AD===s)this._$AH.p(e);else{let r=new bt(s,this),o=r.u(this.options);r.p(e),this.T(o),this._$AH=r}}_$AC(t){let e=Zt.get(t.strings);return e===void 0&&Zt.set(t.strings,e=new F(t)),e}k(t){At(this._$AH)||(this._$AH=[],this._$AR());let e=this._$AH,i,s=0;for(let r of t)s===e.length?e.push(i=new n(this.O(I()),this.O(I()),this,this.options)):i=e[s],i._$AI(r),s++;s<e.length&&(this._$AR(i&&i._$AB.nextSibling,s),e.length=s)}_$AR(t=this._$AA.nextSibling,e){for(this._$AP?.(!1,!0,e);t!==this._$AB;){let i=jt(t).nextSibling;jt(t).remove(),t=i}}setConnected(t){this._$AM===void 0&&(this._$Cv=t,this._$AP?.(t))}},R=class{get tagName(){return this.element.tagName}get _$AU(){return this._$AM._$AU}constructor(t,e,i,s,r){this.type=1,this._$AH=g,this._$AN=void 0,this.element=t,this.name=e,this._$AM=s,this.options=r,i.length>2||i[0]!==""||i[1]!==""?(this._$AH=Array(i.length-1).fill(new String),this.strings=i):this._$AH=g}_$AI(t,e=this,i,s){let r=this.strings,o=!1;if(r===void 0)t=L(this,t,e,0),o=!W(t)||t!==this._$AH&&t!==T,o&&(this._$AH=t);else{let l=t,a,d;for(t=r[0],a=0;a<r.length-1;a++)d=L(this,l[i+a],e,a),d===T&&(d=this._$AH[a]),o||=!W(d)||d!==this._$AH[a],d===g?t=g:t!==g&&(t+=(d??"")+r[a+1]),this._$AH[a]=d}o&&!s&&this.j(t)}j(t){t===g?this.element.removeAttribute(this.name):this.element.setAttribute(this.name,t??"")}},_t=class extends R{constructor(){super(...arguments),this.type=3}j(t){this.element[this.name]=t===g?void 0:t}},xt=class extends R{constructor(){super(...arguments),this.type=4}j(t){this.element.toggleAttribute(this.name,!!t&&t!==g)}},$t=class extends R{constructor(t,e,i,s,r){super(t,e,i,s,r),this.type=5}_$AI(t,e=this){if((t=L(this,t,e,0)??g)===T)return;let i=this._$AH,s=t===g&&i!==g||t.capture!==i.capture||t.once!==i.once||t.passive!==i.passive,r=t!==g&&(i===g||s);s&&this.element.removeEventListener(this.name,this,i),r&&this.element.addEventListener(this.name,this,t),this._$AH=t}handleEvent(t){typeof this._$AH=="function"?this._$AH.call(this.options?.host??this.element,t):this._$AH.handleEvent(t)}},St=class{constructor(t,e,i){this.element=t,this.type=6,this._$AN=void 0,this._$AM=e,this.options=i}get _$AU(){return this._$AM._$AU}_$AI(t){L(this,t)}};var Be=Et.litHtmlPolyfillSupport;Be?.(F,q),(Et.litHtmlVersions??=[]).push("3.3.3");var k=(n,t,e)=>{let i=e?.renderBefore??t,s=i._$litPart$;if(s===void 0){let r=e?.renderBefore??null;i._$litPart$=s=new q(t.insertBefore(I(),r),r,void 0,e??{})}return s._$AI(n),s};var Ct=globalThis,x=class extends S{constructor(){super(...arguments),this.renderOptions={host:this},this._$Do=void 0}createRenderRoot(){let t=super.createRenderRoot();return this.renderOptions.renderBefore??=t.firstChild,t}update(t){let e=this.render();this.hasUpdated||(this.renderOptions.isConnected=this.isConnected),super.update(t),this._$Do=k(e,this.renderRoot,this.renderOptions)}connectedCallback(){super.connectedCallback(),this._$Do?.setConnected(!0)}disconnectedCallback(){super.disconnectedCallback(),this._$Do?.setConnected(!1)}render(){return T}};x._$litElement$=!0,x.finalized=!0,Ct.litElementHydrateSupport?.({LitElement:x});var Ke=Ct.litElementPolyfillSupport;Ke?.({LitElement:x});(Ct.litElementVersions??=[]).push("4.2.2");var w=n=>n.slice(0,n.indexOf("."));var Ye={en:{home:"Home",rooms:"Rooms",other_lights:"Other lights",blinds:"Blinds",on:"On",off:"Off",unavailable:"Unavailable",not_responding:"Not responding",turn_off:"Turn off",undo:"Undo",turned_off:"Turned off",all_lights_off:"All lights off",connecting:"Connecting to Home Assistant…",not_on_panel:"Not shown on the panel",hold:"Hold",more:"More",opening:"Opening",closing:"Closing",lights_on_short:"on",of:"of"},cs:{home:"Domů",rooms:"Místnosti",other_lights:"Další světla",blinds:"Žaluzie",on:"Zapnuto",off:"Vypnuto",unavailable:"Nedostupné",not_responding:"Nereaguje",turn_off:"Zhasnout",undo:"Vrátit",turned_off:"Zhasnuto",all_lights_off:"Vše zhasnuto",connecting:"Připojování k Home Assistantu…",not_on_panel:"Na panelu se nezobrazí",hold:"Podržte",more:"Další",opening:"Otevírá se",closing:"Zavírá se",lights_on_short:"svítí",of:"z"}},se=n=>n?.toLowerCase().startsWith("cs")?"cs":"en",v=(n,t)=>Ye[se(n)][t],Je={en:{one:"light on",other:"lights on"},cs:{one:"světlo svítí",few:"světla svítí",many:"světla svítí",other:"světel svítí"}},ne=new Map,re=(n,t)=>{let e=se(n),i=ne.get(e);i||(i=new Intl.PluralRules(e),ne.set(e,i));let s=Je[e];return s[i.select(t)]??s.other};var Ze={bulb:"M9 18h6M10 21h4M12 3a6 6 0 0 0-3.6 10.8c.7.6 1.1 1.4 1.1 2.2v.5h5V16c0-.8.4-1.6 1.1-2.2A6 6 0 0 0 12 3z",bulbs:"M7 16h4M7.5 19h3M9 5a4 4 0 0 0-2.4 7.2c.5.4.7.9.7 1.5h3.4c0-.6.2-1.1.7-1.5A4 4 0 0 0 9 5zM15 3a4 4 0 0 1 2.4 7.2c-.5.4-.7.9-.7 1.5h-2.2M15.5 15h2",lamp:"M8 3h8l3 8H5zM12 11v9M8 21h8",strip:"M3 9h18v6H3zM7 9v6M12 9v6M17 9v6",blinds:"M3 4h18M5 4v12M19 4v12M5 8h14M5 12h14M5 16h14M12 16v3M11 20h2",thermo:"M14 14.8V5a2 2 0 0 0-4 0v9.8a4 4 0 1 0 4 0zM12 9v7",drop:"M12 3s6 6.6 6 11a6 6 0 0 1-12 0c0-4.4 6-11 6-11z",play:"M7 4.5v15l12-7.5z",pause:"M6.5 4h4v16h-4zM13.5 4h4v16h-4z",prev:"M18 5v14L8 12zM5 5h2.5v14H5z",next:"M6 5v14l10-7zM16.5 5H19v14h-2.5z",lock:"M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",mic:"M12 3a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3zM6 11a6 6 0 0 0 12 0M12 17v4",vol:"M4 9v6h4l5 4V5L8 9zM16.5 9a4 4 0 0 1 0 6M19 6.5a7.5 7.5 0 0 1 0 11",power:"M12 3v8M7.1 6.1a8 8 0 1 0 9.8 0",back:"M15 5l-7 7 7 7",chevdown:"M6 9l6 6 6-6",more:"M5.5 12h.01M12 12h.01M18.5 12h.01",up:"M12 19V5M6 11l6-6 6 6",down:"M12 5v14M6 13l6 6 6-6",stop:"M7 7h10v10H7z",stopf:"M6 6h12v12H6z",plus:"M12 5v14M5 12h14",minus:"M5 12h14",home:"M3 11l9-7 9 7M5 9.5V20h5v-6h4v6h5V9.5",moon:"M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z",bed:"M3 19V6M3 15h18v4M21 15v-3a3 3 0 0 0-3-3h-8v6M6.5 12.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3z",door:"M6 21V4h9v17M3 21h15M12 12.5v.5M15 6l4 1.5V21",film:"M4 5h16v14H4zM8 5v14M16 5v14M4 9.5h4M4 14.5h4M16 9.5h4M16 14.5h4",cloudsun:"M8 2.5V4M2.5 8H4M4.1 4.1l1 1M12.9 4.1l-1 1M5.6 11.2A3.5 3.5 0 1 1 11.9 8M17 21H8.5a4 4 0 1 1 .9-7.9A5 5 0 0 1 18.5 14a3.5 3.5 0 0 1-1.5 7z",flame:"M12 3c1 3 5 5 5 10a5 5 0 0 1-10 0c0-2.5 1.5-4 2.5-5 .3 1.7 1.2 2.6 2.5 3-.6-3 0-5.5 0-8z",snow:"M12 2v20M3.3 7l17.4 10M3.3 17L20.7 7M9 3.5l3 2 3-2M9 20.5l3-2 3 2",auto:"M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM9 16l3-8 3 8M10.1 13.5h3.8",fan:"M12 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM12 10c0-4 1-7 4-7 2 0 3 1.5 3 3 0 3-4 4-7 4M14 12c4 0 7 1 7 4 0 2-1.5 3-3 3-3 0-4-4-4-7M12 14c0 4-1 7-4 7-2 0-3-1.5-3-3 0-3 4-4 7-4M10 12c-4 0-7-1-7-4 0-2 1.5-3 3-3 3 0 4 4 4 7",plug:"M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4",close:"M6 6l12 12M18 6L6 18",check:"M5 12.5l4.5 4.5L19 7",alert:"M12 4l9 16H3zM12 10v4M12 17v.5",offc:"M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM5.6 5.6l12.8 12.8",unlink:"M9 15l-2 2a3 3 0 0 1-4-4l3-3M15 9l2-2a3 3 0 0 1 4 4l-3 3M4 4l16 16",garage:"M3 21V9l9-5 9 5v12M7 21v-9h10v9M7 15h10M7 18h10",washer:"M4 3h16v18H4zM4 7h16M12 10a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM7 5h.01",undo:"M9 14L4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",sofa:"M4 11V8a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3M2 13a2 2 0 0 1 4 0v2h12v-2a2 2 0 0 1 4 0v5H2zM5 18v2M19 18v2",cook:"M4 10h16v10H4zM4 14h16M8 6c0-1 1-1 1-2M12 6c0-1 1-1 1-2M16 6c0-1 1-1 1-2",desk:"M3 9h18M5 9v11M19 9v11M13 9v6h6M8 5h6v4H8z",gear:"M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM12 2v3M12 19v3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1L7 17M17 7l2.1-2.1",shirt:"M8 3l-5 3 2 4 3-1v12h8V9l3 1 2-4-5-3a4 4 0 0 1-8 0z",table:"M3 9h18M6 9v11M18 9v11M8 9V6h8v3",grid:"M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z"},oe=new Set(["play","pause","prev","next","stopf"]),f=(n,t=22)=>ee`<svg class="icon" width=${t} height=${t} viewBox="0 0 24 24" aria-hidden="true" fill=${oe.has(n)?"currentColor":"none"} stroke=${oe.has(n)?"none":"currentColor"} stroke-width=${n==="more"?3.2:2} stroke-linecap="round" stroke-linejoin="round"><path d=${Ze[n]}></path></svg>`;var Xe=["led","strip","pásek","pasek","stripe"],ae=(n,t)=>{let e=n.formatEntityName?.(t,{type:"entity"});return e||n.entities[t.entity_id]?.name||t.attributes.friendly_name||t.entity_id},Qe=(n,t)=>{if(!t)return n;let e=t.toLocaleLowerCase();if(!n.toLocaleLowerCase().startsWith(e)||/[\p{L}\p{N}]/u.test(n.charAt(t.length)))return n;let s=n.slice(t.length).replace(/^[\s\-–:·,]+/,"");return!s||s.length===n.length?n:s.charAt(0).toLocaleUpperCase()+s.slice(1)},j=(n,t,e)=>Qe(ae(n,t),e),P=(n,t)=>{if((n.entities[t]?.icon??n.states[t]?.attributes.icon??"").includes("led-strip"))return!0;let i=n.states[t],s=`${t} ${i?ae(n,i):""}`.toLocaleLowerCase();return Xe.some(r=>new RegExp(`(^|[^\\p{L}])${r}([^\\p{L}]|$)`,"u").test(s))};var b=_`
  :host {
    --wv-primary: #0a84ff;
    --wv-primary-light: #5ac8ff;
    --wv-primary-dark: #003dff;
    --wv-surface: #0f172a;
    --wv-elevated: #1e293b;
    --wv-border: #2e3a4d;
    --wv-text: #f8fafc;
    --wv-text-2: #94a3b8;
    --wv-accent: #22d3ee;
    --wv-success: #22c55e;
    --wv-warning: #f59e0b;
    --wv-error: #ef4444;
    --wv-warm: #fbbf24;
    --wv-heat: #f97316;
    --wv-media: #8b5cf6;
    --wv-card: rgba(30, 41, 59, 0.66);
    --wv-card-line: rgba(148, 163, 184, 0.22);
    --wv-font: "WallView Inter", "Inter", system-ui, sans-serif;
    font-family: var(--wv-font);
    font-variant-numeric: tabular-nums;
    color: var(--wv-text);
    -webkit-font-smoothing: antialiased;
    -webkit-tap-highlight-color: transparent;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
`,X=_`
  .wv-bg {
    background:
      radial-gradient(260px 200px at 8% 108%, rgba(10, 132, 255, 0.3), rgba(10, 132, 255, 0) 70%),
      radial-gradient(240px 170px at 100% 96%, rgba(0, 61, 255, 0.22), rgba(0, 61, 255, 0) 70%),
      radial-gradient(220px 160px at 96% -8%, rgba(34, 211, 238, 0.1), rgba(34, 211, 238, 0) 70%),
      linear-gradient(180deg, #0d1526, #0f172a 60%, #0e1830);
  }
`,N=_`
  :host {
    display: block;
    height: 100%;
    min-height: 104px;
    contain: content;
  }
  .tile {
    position: relative;
    box-sizing: border-box;
    height: 100%;
    border-radius: 20px;
    background: var(--wv-card);
    border: 1px solid var(--wv-card-line);
    padding: 12px;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    cursor: pointer;
  }
  .tile.flat {
    background: transparent;
    border-style: dashed;
    cursor: default;
  }
  .tile.pressed::after {
    content: "";
    position: absolute;
    inset: 0;
    background: rgba(255, 255, 255, 0.08);
    pointer-events: none;
  }
  .ico {
    width: 36px;
    height: 36px;
    border-radius: 18px;
    display: grid;
    place-items: center;
    background: rgba(148, 163, 184, 0.14);
    color: var(--wv-text-2);
    flex: none;
  }
  .flat .ico {
    background: transparent;
    border: 1px solid var(--wv-card-line);
  }
  .more {
    position: absolute;
    right: 0;
    top: 0;
    width: 48px;
    height: 48px;
    display: grid;
    place-items: center;
    color: var(--wv-text-2);
  }
  .more span {
    width: 36px;
    height: 36px;
    border-radius: 18px;
    display: grid;
    place-items: center;
    background: rgba(148, 163, 184, 0.14);
  }
  .name {
    margin-top: auto;
    font-size: 16px;
    font-weight: 500;
    line-height: 20px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .val {
    font-size: 26px;
    font-weight: 600;
    letter-spacing: -0.4px;
    line-height: 28px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .val small {
    font-size: 14px;
    font-weight: 500;
    color: var(--wv-text-2);
    letter-spacing: 0;
  }
  .val.txt {
    font-size: 18px;
    font-weight: 500;
    color: var(--wv-text-2);
    letter-spacing: 0;
  }
  .val.bright {
    color: var(--wv-text);
  }
  .val.pending {
    opacity: 0.6;
  }
  .val.warn {
    font-size: 16px;
    font-weight: 600;
    color: var(--wv-warning);
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .l2 {
    font-size: 14px;
    line-height: 18px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .l3 {
    font-size: 13px;
    line-height: 16px;
    color: var(--wv-text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .hd {
    display: flex;
    gap: 6px;
    align-items: center;
    min-width: 0;
    color: var(--wv-primary-light);
  }
  .hd .name {
    margin-top: 0;
    color: var(--wv-text);
  }
  .btns {
    margin-top: auto;
    display: flex;
    gap: 12px;
  }
  .btns button {
    flex: 1;
    height: 44px;
    border-radius: 14px;
    display: grid;
    place-items: center;
    background: rgba(148, 163, 184, 0.14);
    border: 1px solid var(--wv-card-line);
    color: var(--wv-text);
    font: inherit;
    padding: 0;
  }
  .btns button.stop {
    background: var(--wv-text);
    color: var(--wv-surface);
  }
  .warm {
    background: linear-gradient(150deg, rgba(251, 191, 36, 0.3), rgba(251, 191, 36, 0.07) 62%), var(--wv-card);
    border-color: rgba(251, 191, 36, 0.38);
  }
  .warm .ico {
    background: rgba(251, 191, 36, 0.24);
    color: var(--wv-warm);
  }
  .blue {
    background: linear-gradient(150deg, rgba(10, 132, 255, 0.28), rgba(10, 132, 255, 0.06) 62%), var(--wv-card);
    border-color: rgba(10, 132, 255, 0.38);
  }
  .blue .ico {
    background: rgba(10, 132, 255, 0.24);
    color: var(--wv-primary-light);
  }
  .heat {
    background: linear-gradient(150deg, rgba(249, 115, 22, 0.26), rgba(249, 115, 22, 0.05) 62%), var(--wv-card);
    border-color: rgba(249, 115, 22, 0.36);
  }
  .heat .ico {
    background: rgba(249, 115, 22, 0.22);
    color: #fdba74;
  }
  .media {
    background: linear-gradient(150deg, rgba(139, 92, 246, 0.32), rgba(139, 92, 246, 0.06) 62%), var(--wv-card);
    border-color: rgba(139, 92, 246, 0.4);
  }
  .media .ico {
    background: rgba(139, 92, 246, 0.3);
    color: #ddd6fe;
  }
  .ok .ico {
    background: rgba(34, 197, 94, 0.2);
    color: var(--wv-success);
  }
  .unavailable .ico {
    color: #64748b;
  }
  .unavailable .name {
    color: var(--wv-text-2);
  }
`;var Q=class{constructor(t,e,i="[data-press]"){this.host=t;this.handlers=e;this.selector=i;this.pointerId=-1;this.x=0;this.y=0;this.long=!1;this.pressTimer=0;this.longTimer=0;this.contextMenu=t=>t.preventDefault();this.down=t=>{if(!t.isPrimary)return;let e=t.composedPath().find(i=>i instanceof HTMLElement&&i.matches(this.selector))??void 0;!e||e.hasAttribute("disabled")||(this.reset(),this.target=e,this.pointerId=t.pointerId,this.x=t.clientX,this.y=t.clientY,this.long=!1,this.pressTimer=window.setTimeout(()=>this.handlers.pressed(e,!0),60),this.handlers.longPress&&e.hasAttribute("data-long")&&(this.longTimer=window.setTimeout(()=>{this.long=!0,this.handlers.pressed(e,!1),this.handlers.longPress?.(e)},600)))};this.move=t=>{!this.target||t.pointerId!==this.pointerId||Math.hypot(t.clientX-this.x,t.clientY-this.y)>10&&this.reset()};this.up=t=>{if(!this.target||t.pointerId!==this.pointerId)return;let e=this.target,i=this.long;this.reset(),!i&&(this.handlers.pressed(e,!0),window.setTimeout(()=>this.handlers.pressed(e,!1),80),this.handlers.tap(e))};this.cancel=()=>this.reset()}attach(){this.host.addEventListener("pointerdown",this.down),this.host.addEventListener("pointermove",this.move),this.host.addEventListener("pointerup",this.up),this.host.addEventListener("pointercancel",this.cancel),this.host.addEventListener("contextmenu",this.contextMenu)}detach(){this.host.removeEventListener("pointerdown",this.down),this.host.removeEventListener("pointermove",this.move),this.host.removeEventListener("pointerup",this.up),this.host.removeEventListener("pointercancel",this.cancel),this.host.removeEventListener("contextmenu",this.contextMenu),this.reset()}reset(){window.clearTimeout(this.pressTimer),window.clearTimeout(this.longTimer),this.target&&this.handlers.pressed(this.target,!1),this.target=void 0,this.pointerId=-1}};var ti=5e3,le=4e3,Tt=(n,t,e)=>{n.dispatchEvent(new CustomEvent(t,{detail:e,bubbles:!0,composed:!0}))},$=class extends x{constructor(){super(...arguments);this.active=!1;this.failedUntil=0;this.failTimer=0;this.press=new Q(this,{tap:e=>this.onTap(e),longPress:e=>this.onLongPress(e),pressed:(e,i)=>e.classList.toggle("pressed",i)})}get hass(){return this._hass}set hass(e){this._hass=e,e&&this.pending&&this.pending.expected(e)&&this.settle(),this.requestUpdate()}setConfig(e){this.validate(e),this.config=e,this.requestUpdate()}getCardSize(){return 2}getGridOptions(){return{columns:6,rows:2,min_columns:6,min_rows:2}}setActive(e){this.active=e}onTap(e){}onLongPress(e){this.openDetails()}openDetails(){Tt(this,"wallview-details",{config:this.config,areaName:this.areaName})}connectedCallback(){super.connectedCallback(),this.press.attach()}disconnectedCallback(){super.disconnectedCallback(),this.press.detach(),window.clearTimeout(this.pending?.timer),window.clearTimeout(this.failTimer),this.pending=void 0}get failed(){return Date.now()<this.failedUntil}get disconnected(){return this._hass?.connected===!1}command(e,i,s){if(!this._hass||this.disconnected)return;window.clearTimeout(this.pending?.timer);let r=window.setTimeout(()=>this.fail(),ti);this.pending={entities:e,expected:i,timer:r},Tt(this,"wallview-pending",{delta:1}),this.requestUpdate(),s().catch(()=>this.fail())}settle(){this.pending&&(window.clearTimeout(this.pending.timer),this.pending=void 0,Tt(this,"wallview-pending",{delta:-1}))}fail(){this.pending&&(this.settle(),this.failedUntil=Date.now()+le,window.clearTimeout(this.failTimer),this.failTimer=window.setTimeout(()=>this.requestUpdate(),le),this.requestUpdate())}};var tt=n=>n==="on"||n==="open"||n==="opening",ei=(n,t)=>{let e=t.filter(s=>n.states[s]&&n.states[s].state!=="unavailable");if(e.some(s=>tt(n.states[s].state)))return{service:"turn_off",targets:e.filter(s=>tt(n.states[s].state))};let i=e.filter(s=>!P(n,s));return{service:"turn_on",targets:i.length?i:e}},et=class extends ${static{this.styles=[b,N]}static getConfigForm(){return{schema:[{name:"entities",required:!0,selector:{entity:{multiple:!0}}},{name:"name",selector:{text:{}}}]}}entities(){return this.config.entities}validate(t){if(!Array.isArray(t.entities)||!t.entities.length)throw new Error("entities are required")}onTap(t){let e=this.hass;if(!e)return;if(t.dataset.press==="more")return this.openDetails();let i=w(this.config.entities[0]);if(i==="cover")return this.openDetails();let{service:s,targets:r}=ei(e,this.config.entities);if(!r.length)return;let o=s==="turn_on";this.command(r,l=>r.every(a=>tt(l.states[a]?.state)===o),()=>e.callService(i,s,{},{entity_id:r}))}render(){let t=this.hass;if(!t||!this.config)return g;let e=t.locale?.language,i=this.config.entities.filter(d=>t.states[d]),s=i.filter(d=>tt(t.states[d].state)).length,r=w(this.config.entities[0])==="cover",o=this.config.name??v(e,this.config.kind??(r?"blinds":"other_lights")),l=s?r?"blue":"warm":"",a=this.failed?h`<div class="val warn">${f("alert",18)}${v(e,"not_responding")}</div>`:s?h`<div class="val${this.pending?" pending":""}">${s} ${v(e,"lights_on_short")} <small>${v(e,"of")} ${i.length}</small></div>`:h`<div class="val txt${this.pending?" pending":""}">${v(e,"off")}</div>`;return h`<div class="tile ${l}" data-press=${this.disconnected?g:"body"} data-long>
      <div class="ico">${f(r?"blinds":"bulbs")}</div>
      <div class="more" data-press="more"><span>${f("more",18)}</span></div>
      <div class="name">${o}</div>
      ${a}
    </div>`}};var ii=500,de=6e3,ce=600,he=1500,ni=new Set(["door","window","garage_door","opening"]),si={color_temp:"color_temp_kelvin",hs:"hs_color",rgb:"rgb_color",rgbw:"rgbw_color",rgbww:"rgbww_color",xy:"xy_color"},pe=(n,t)=>{let e=n.entities[t];return!e||e.hidden||e.entity_category?!1:!(e.device_id&&n.devices[e.device_id]?.manufacturer==="WallView")},ri=(n,t)=>{let e=n.entities[t];return e?.area_id??(e?.device_id?n.devices[e.device_id]?.area_id??void 0:void 0)},oi=n=>Object.keys(n.states).filter(t=>w(t)==="light"&&n.states[t].state==="on"&&pe(n,t)&&!Array.isArray(n.states[t].attributes.entity_id)),ai=n=>Object.values(n.states).filter(t=>pe(n,t.entity_id)).filter(t=>{let e=w(t.entity_id),i=String(t.attributes.device_class??"");return e==="binary_sensor"?ni.has(i)&&t.state==="on":e==="lock"?t.state==="unlocked"||t.state==="open":e==="cover"?(i==="garage"||i==="gate")&&t.state!=="closed":!1}).map(t=>t.entity_id),li=(n,t)=>t.map(e=>{let i=n.states[e],s={};typeof i.attributes.brightness=="number"&&(s.brightness=i.attributes.brightness);let r=si[String(i.attributes.color_mode??"")];return r&&i.attributes[r]!==void 0&&i.attributes[r]!==null&&(s[r]=i.attributes[r]),{entity_id:e,data:s}}),di=n=>{let t=new Map;for(let e of n){let i=JSON.stringify(e.data),s=t.get(i);s?s.entity_id.push(e.entity_id):t.set(i,{data:e.data,entity_id:[e.entity_id]})}return[...t.values()]},it=class extends ${constructor(){super(...arguments);this.lights=[];this.open=[];this.aggregateTimer=0;this.clockTimer=0;this.undoTimer=0;this.done=new Map}static{this.styles=[b,_`
      :host {
        display: block;
        position: relative;
        height: 280px;
      }
      .clock {
        position: absolute;
        left: 0;
        right: 0;
        top: 4px;
        text-align: center;
        font-size: 88px;
        font-weight: 300;
        letter-spacing: -3px;
        line-height: 88px;
      }
      .date {
        position: absolute;
        left: 0;
        right: 0;
        top: 94px;
        text-align: center;
        font-size: 16px;
        color: var(--wv-text-2);
      }
      .vals {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 122px;
        height: 36px;
        display: flex;
        justify-content: center;
        gap: 18px;
      }
      .v {
        display: flex;
        align-items: center;
        gap: 6px;
        font-size: 16px;
        font-weight: 500;
        color: var(--wv-primary-light);
      }
      .v span {
        color: var(--wv-text);
      }
      .slot {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 164px;
        height: 56px;
        box-sizing: border-box;
        border-radius: 18px;
        background: var(--wv-card);
        border: 1px solid var(--wv-card-line);
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 0 6px 0 10px;
      }
      .num {
        width: 36px;
        flex: none;
        text-align: center;
        font-size: 26px;
        font-weight: 600;
        color: var(--wv-warm);
      }
      .badge {
        width: 36px;
        height: 36px;
        border-radius: 18px;
        flex: none;
        display: grid;
        place-items: center;
        background: rgba(34, 197, 94, 0.18);
        color: var(--wv-success);
      }
      .badge.warn {
        background: rgba(245, 158, 11, 0.18);
        color: var(--wv-warning);
      }
      .tx {
        flex: 1;
        min-width: 0;
      }
      .tx div {
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }
      .tx div:first-child {
        font-size: 16px;
        font-weight: 600;
      }
      .tx div:last-child {
        font-size: 13px;
        color: var(--wv-text-2);
      }
      .tx .warn {
        color: var(--wv-warning) !important;
      }
      .pill {
        height: 44px;
        padding: 0 14px;
        border-radius: 22px;
        display: flex;
        align-items: center;
        gap: 6px;
        font: inherit;
        font-size: 16px;
        font-weight: 600;
        color: var(--wv-text);
        background: rgba(148, 163, 184, 0.16);
        border: 1px solid var(--wv-card-line);
        flex: none;
      }
      .pill[disabled] {
        opacity: 0.45;
      }
      .scenes {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 228px;
        height: 56px;
        display: grid;
        grid-template-columns: repeat(4, 1fr);
        gap: 8px;
      }
      .scene {
        border-radius: 16px;
        background: var(--wv-card);
        border: 1px solid var(--wv-card-line);
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: 4px;
        font-size: 13px;
        font-weight: 500;
        color: var(--wv-text);
        overflow: hidden;
        position: relative;
      }
      .scene span {
        max-width: 62px;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }
      .scene svg {
        color: var(--wv-text-2);
      }
      .scene.done {
        border-color: rgba(34, 197, 94, 0.55);
        background: rgba(34, 197, 94, 0.14);
      }
      .scene.done svg {
        color: var(--wv-success);
      }
      .pressed::after {
        content: "";
        position: absolute;
        inset: 0;
        background: rgba(255, 255, 255, 0.08);
        pointer-events: none;
      }
    `]}entities(){let e=this.config;return[e.weather,e.temperature,e.humidity,e.mode,...e.scenes??[]].filter(i=>!!i)}validate(){}setActive(e){e!==this.active&&(super.setActive(e),window.clearInterval(this.aggregateTimer),window.clearTimeout(this.clockTimer),e&&(this.aggregate(),this.aggregateTimer=window.setInterval(()=>this.aggregate(),ii),this.tick()))}disconnectedCallback(){super.disconnectedCallback(),this.setActive(!1),window.clearTimeout(this.undoTimer)}tick(){this.requestUpdate();let e=new Date;this.clockTimer=window.setTimeout(()=>this.tick(),6e4-(e.getSeconds()*1e3+e.getMilliseconds())+20)}aggregate(){let e=this.hass;if(!e)return;let i=oi(e),s=ai(e);(i.join()!==this.lights.join()||s.join()!==this.open.join())&&(this.lights=i,this.open=s,this.requestUpdate())}onTap(e){let i=this.hass;if(!i)return;let s=e.dataset.press;if(s==="off"&&this.lights.length){let r=li(i,this.lights),o=this.lights;this.lights=[],this.undo={lights:r,until:Date.now()+de,armedAt:Date.now()+ce},window.clearTimeout(this.undoTimer),this.undoTimer=window.setTimeout(()=>this.endUndo(),de),window.setTimeout(()=>this.requestUpdate(),ce),this.command(o,l=>o.every(a=>l.states[a]?.state!=="on"),()=>i.callService("light","turn_off",{},{entity_id:o}));return}if(s==="undo"&&this.undo&&Date.now()>=this.undo.armedAt){let r=di(this.undo.lights);this.lights=this.undo.lights.map(o=>o.entity_id),this.endUndo();for(let o of r)i.callService("light","turn_on",o.data,{entity_id:o.entity_id});return}if(s?.startsWith("scene:")){let r=s.slice(6);this.done.set(r,Date.now()+he),window.setTimeout(()=>this.requestUpdate(),he),i.callService(w(r),"turn_on",{},{entity_id:r}),this.requestUpdate()}}endUndo(){window.clearTimeout(this.undoTimer),this.undo=void 0,this.requestUpdate()}value(e,i,s){let r=i?e.states[i]:void 0;if(!r||r.state==="unavailable")return g;let o=w(r.entity_id)==="weather"&&typeof r.attributes.temperature=="number"?`${new Intl.NumberFormat(e.locale.language).format(r.attributes.temperature)} °C`:e.formatEntityState?e.formatEntityState(r):r.state;return h`<div class="v">${f(s,18)}<span>${o}</span></div>`}statusSlot(e){let i=e.locale.language,s=this.open.map(r=>j(e,e.states[r]));if(this.undo){let r=Date.now()>=this.undo.armedAt;return h`<div class="badge">${f("check")}</div><div class="tx"><div>${v(i,"turned_off")}</div><div>${this.undo.lights.length} · ${this.rooms(e,this.undo.lights.map(o=>o.entity_id))}</div></div>
        <button class="pill" data-press="undo" ?disabled=${!r}>${f("undo",18)}${v(i,"undo")}</button>`}if(this.lights.length){let r=s.length?h`<div class="warn">${s.join(", ")}</div>`:h`<div>${this.rooms(e,this.lights)}</div>`;return h`<div class="num">${this.lights.length}</div><div class="tx"><div>${re(i,this.lights.length)}</div>${r}</div>
        <button class="pill" data-press="off" ?disabled=${this.disconnected}>${v(i,"turn_off")}</button>`}return s.length?h`<div class="badge warn">${f("door")}</div><div class="tx"><div class="warn">${s[0]}</div><div>${s.slice(1).join(", ")}</div></div>`:h`<div class="badge">${f("check")}</div><div class="tx"><div>${v(i,"all_lights_off")}</div><div></div></div>`}rooms(e,i){return[...new Set(i.map(r=>ri(e,r)).filter(r=>!!r).map(r=>e.areas[r]?.name??r))].join(", ")}render(){let e=this.hass;if(!e||!this.config)return g;let i=e.locale.language,s=new Date,r=e.locale.time_format==="12",o=new Intl.DateTimeFormat(i,{hour:"numeric",minute:"2-digit",hour12:r}).format(s),l=new Intl.DateTimeFormat(i,{weekday:"long",day:"numeric",month:"long"}).format(s),a=(this.config.scenes??[]).filter(d=>e.states[d]).slice(0,4);return h`
      <div class="clock">${o}</div>
      <div class="date">${l}</div>
      <div class="vals">${this.value(e,this.config.weather,"cloudsun")}${this.value(e,this.config.temperature,"thermo")}${this.value(e,this.config.humidity,"drop")}</div>
      <div class="slot">${this.statusSlot(e)}</div>
      <div class="scenes">
        ${a.map(d=>{let p=(this.done.get(d)??0)>Date.now();return h`<div class="scene${p?" done":""}" data-press=${`scene:${d}`}>${f(p?"check":"home")}<span>${j(e,e.states[d])}</span></div>`})}
      </div>
    `}};var ci=new Set(["light","switch","fan","input_boolean"]),fe=new Set(["garage","gate","door"]),kt=new Set(["off","closed","idle","standby","paused","unavailable","unknown"]),ue=1500,ge=n=>{let t=w(n.entity_id);return ci.has(t)?"toggle":t==="cover"?fe.has(String(n.attributes.device_class??""))?"door":"blinds":t==="media_player"?"media":t==="climate"||t==="water_heater"?"climate":t==="lock"||t==="alarm_control_panel"?"lock":t==="scene"||t==="script"||t==="button"?"run":t==="valve"||t==="vacuum"?"details":"readonly"},hi=n=>{let t=w(n.entity_id);return t==="light"?(n.attributes.supported_color_modes??[]).some(i=>i!=="onoff"):t==="fan"?typeof n.attributes.percentage=="number":t==="media_player"},me=(n,t)=>`${new Intl.NumberFormat(n.locale?.language??"en",{maximumFractionDigits:0}).format(t)} %`,pi=(n,t)=>{let e=w(t.entity_id),i=String(t.attributes.device_class??"");switch(e){case"light":return P(n,t.entity_id)?"strip":"bulb";case"switch":case"input_boolean":return"plug";case"fan":return"fan";case"cover":return fe.has(i)?"garage":"blinds";case"climate":case"water_heater":return"thermo";case"media_player":return t.state==="playing"?"pause":"play";case"lock":return"lock";case"scene":case"script":return"home";case"sensor":return i==="humidity"?"drop":i==="temperature"?"thermo":"gear";default:return"gear"}},nt=class extends ${constructor(){super(...arguments);this.doneUntil=0}static{this.styles=[b,N]}static getStubConfig(e){return{type:"custom:wallview-tile",entity:Object.keys(e.states).find(i=>w(i)==="light")??""}}static getConfigForm(){return{schema:[{name:"entity",required:!0,selector:{entity:{}}},{name:"name",selector:{text:{}}}]}}entities(){return[this.config.entity]}validate(e){if(!e.entity||typeof e.entity!="string")throw new Error("entity is required")}get stateObj(){return this.hass?.states[this.config?.entity]}onTap(e){let i=this.stateObj,s=this.hass;if(!i||!s)return;let r=e.dataset.press,o=i.entity_id,l=w(o);if(r==="more")return this.openDetails();if(r==="open"||r==="close"||r==="stop"){let a=r==="stop"?"stop_cover":`${r}_cover`;this.command([o],()=>!0,()=>s.callService("cover",a,{},{entity_id:o}));return}switch(ge(i)){case"toggle":{let a=!kt.has(i.state);this.command([o],d=>d.states[o]?.state==="off"===a,()=>s.callService(l,a?"turn_off":"turn_on",{},{entity_id:o}));return}case"media":{let a=i.state==="playing";this.command([o],d=>d.states[o]?.state==="playing"!==a,()=>s.callService("media_player","media_play_pause",{},{entity_id:o}));return}case"run":this.doneUntil=Date.now()+ue,window.setTimeout(()=>this.requestUpdate(),ue),s.callService(l,l==="button"?"press":"turn_on",{},{entity_id:o}),this.requestUpdate();return;case"readonly":return;default:this.openDetails()}}value(e,i,s){let r=e.locale?.language;if(i.state==="unavailable")return h`<div class="val txt">${v(r,"unavailable")}</div>`;if(this.failed)return h`<div class="val warn">${f("alert",18)}${v(r,"not_responding")}</div>`;let o=this.pending?" pending":"";if(s==="toggle"&&w(i.entity_id)==="light"&&i.state==="on"&&typeof i.attributes.brightness=="number")return h`<div class="val${o}">${me(e,i.attributes.brightness/255*100)}</div>`;if(s==="climate"){let p=i.attributes.current_temperature,c=i.attributes.temperature,m=(u,y)=>`${new Intl.NumberFormat(r??"en",{minimumFractionDigits:y,maximumFractionDigits:1}).format(Number(u))}°`;if(typeof p=="number")return h`<div class="val">${m(p,1)}${typeof c=="number"?h` <small>→ ${m(c,0)}</small>`:g}</div>`}if(s==="run")return Date.now()<this.doneUntil?h`<div class="val txt" style="color: var(--wv-success)">${f("check",22)}</div>`:h`<div class="val txt">&nbsp;</div>`;let l=e.formatEntityState?e.formatEntityState(i):i.state,a=/\d/.test(l)&&s!=="readonly",d=s==="readonly"||s==="door"||s==="lock"||!kt.has(i.state);return h`<div class="val${a?"":" txt"}${d&&!a?" bright":""}${o}">${l}</div>`}tone(e,i){if(e.state==="unavailable")return"unavailable";if(i==="readonly")return"flat";if(i==="run"&&Date.now()<this.doneUntil)return"ok";let s=w(e.entity_id);return kt.has(e.state)?"":s==="light"?"warm":s==="media_player"?"media":i==="climate"?e.attributes.hvac_action==="heating"||e.state==="heat"?"heat":"blue":s==="cover"||s==="fan"||s==="switch"?"blue":""}render(){let e=this.hass,i=this.stateObj;if(!e||!this.config)return g;if(!i)return h`<div class="tile flat unavailable"><div class="ico">${f("offc")}</div><div class="name">${this.config.entity}</div></div>`;let s=ge(i),r=i.state==="unavailable"||this.disconnected,o=this.config.name??j(e,i,this.areaName),l=e.entities[i.entity_id]?.icon,a=l?h`<ha-icon .icon=${l} style="--mdc-icon-size: 22px; width: 22px; height: 22px"></ha-icon>`:f(pi(e,i)),d=s==="readonly"?g:"body",p=(s==="toggle"||s==="media")&&hi(i)&&!r;if(s==="blinds"){let m=i.state==="opening",u=i.state==="closing",y=i.attributes.current_position,mt=e.locale?.language,Ut=u?v(mt,"closing"):m?v(mt,"opening"):e.formatEntityState?e.formatEntityState(i):i.state,Ne=typeof y=="number"?`${Ut} · ${me(e,y)}`:Ut;return h`<div class="tile ${this.tone(i,s)}" data-press=${r?g:"body"} data-long>
        <div class="hd">${f("blinds",18)}<div class="name">${o}</div></div>
        <div class="l2">${this.failed?v(mt,"not_responding"):Ne}</div>
        <div class="btns">
          <button data-press=${m?"stop":"open"} class=${m?"stop":""} ?disabled=${r} aria-label="open">${f(m?"stopf":"up",m?18:22)}</button>
          <button data-press=${u?"stop":"close"} class=${u?"stop":""} ?disabled=${r} aria-label="close">${f(u?"stopf":"down",u?18:22)}</button>
        </div>
      </div>`}let c=s==="media"&&i.state!=="off";return h`<div class="tile ${this.tone(i,s)}" data-press=${r?g:d} ?data-long=${p}>
      <div class="ico">${a}</div>
      ${p?h`<div class="more" data-press="more"><span>${f("more",18)}</span></div>`:g}
      <div class="name">${o}</div>
      ${c?h`<div class="l2">${String(i.attributes.media_title??"")}</div><div class="l3">${String(i.attributes.media_artist??"")}</div>`:this.value(e,i,s)}
    </div>`}};var st=class extends ${static{this.styles=[b,N]}entities(){return[]}validate(){}render(){if(!this.config)return g;let t=typeof this.config.message=="string"?this.config.message:v(this.hass?.locale?.language,"not_on_panel");return h`<div class="tile flat"><div class="ico">${f("offc")}</div><div class="name">${String(this.config.type??"")}</div><div class="l3">${t}</div></div>`}};var ve="WallView Inter",we=n=>{if(typeof FontFace>"u"||!document.fonts)return;for(let e of document.fonts)if(e.family.replace(/"/g,"")===ve)return;let t=new FontFace(ve,`url("${new URL("inter.woff2",n).href}") format("woff2")`,{weight:"100 900",display:"block"});document.fonts.add(t)};var ye=n=>n.pointerDown||n.intercomOpen?!1:n.displayOff||n.now-n.waitingSince>=18e5?!0:!n.overlayOpen&&n.pendingCommands===0&&n.now-n.lastTouch>=3e4,be=n=>{if(n.current){if(n.atLoad&&n.current!==n.atLoad)return"updated";if(n.atLoad&&n.builtIn!==n.atLoad&&n.guard!==Ht(n.builtIn,n.atLoad))return"stale-bundle"}},Ht=(n,t)=>`${n}->${t}`,rt="#wallview-ready",ot=n=>n.endsWith(rt)?n.slice(0,-rt.length):n;var _e="custom:wallview-view",ui="custom:wallview-tile",xe="custom:wallview-group",gi="custom:wallview-home",mi="WallView",fi=new Set(["garage","gate","door"]),Lt=["light","cover","climate","media_player","fan","switch","valve","vacuum","lock","scene","script"],vi=new Set(["vacuum","valve"]),wi=120,Se=(n,t)=>t?n.devices[t]?.area_id??void 0:void 0,Rt=(n,t)=>{let e=n.entities[t];return e?.area_id??Se(n,e?.device_id)},yi=(n,t)=>!!t&&n.devices[t]?.manufacturer===mi,Pt=(n,t)=>{let e=n.entities[t];return!e||e.hidden||e.entity_category||yi(n,e.device_id)?!1:t in n.states},bi=(n,t)=>n==="lock"?!!t.allow_locks:vi.has(n)?!!t.allow_more_info:Lt.includes(n),at=(n,t,e)=>Object.keys(n.entities).filter(i=>w(i)==="sensor"&&Pt(n,i)&&Rt(n,i)===t).find(i=>n.states[i].attributes.device_class===e),_i=(n,t,e)=>Object.keys(n.entities).filter(i=>Pt(n,i)&&Rt(n,i)===t).map(i=>({entity:i,domain:w(i)})).filter(i=>bi(i.domain,e)).sort((i,s)=>Lt.indexOf(i.domain)-Lt.indexOf(s.domain)),$e=n=>({type:ui,entity:n.entity}),xi=(n,t)=>t.domain==="cover"&&fi.has(String(n.states[t.entity]?.attributes.device_class??"")),$i=(n,t,e)=>{if(t.length<=e)return t.map($e);let i=t.find(u=>u.domain==="light"&&!P(n,u.entity)),s=i?[i,...t.filter(u=>u!==i)]:t,r=s.filter(u=>u.domain==="light"),o=s.filter(u=>u.domain==="cover"&&!xi(n,u)),l=[],a=!1,d=!1,p=s.length,c=r[0],m=r.filter(u=>u!==c);m.length>1&&(a=!0,p-=m.length-1),p>e&&o.length>1&&(d=!0,p-=o.length-1);for(let u of s){if(a&&m.includes(u)){u===m[0]&&l.push({type:xe,kind:"other_lights",entities:m.map(y=>y.entity)});continue}if(d&&o.includes(u)){u===o[0]&&l.push({type:xe,kind:"blinds",entities:o.map(y=>y.entity)});continue}l.push($e(u))}return l},Si=(n,t,e)=>{let i=new Set(t.hidden_areas??[]),s=Object.keys(n.areas),r=(t.area_order??[]).filter(a=>s.includes(a)),o=s.filter(a=>!r.includes(a)),l=[...r,...o].filter(a=>!i.has(a));return e&&l.includes(e)?[e,...l.filter(a=>a!==e)]:l},Ei=(n,t,e)=>{let i=t.home??{},s=i.weather??Object.keys(n.states).find(d=>w(d)==="weather"),r=i.temperature??(e?at(n,e,"temperature"):void 0),o=i.humidity??(e?at(n,e,"humidity"):void 0),l=i.scenes??Object.keys(n.states).filter(d=>w(d)==="scene"&&Pt(n,d)&&!Rt(n,d)).slice(0,4),a={type:gi,scenes:l};return s&&(a.weather=s),r&&(a.temperature=r),o&&(a.humidity=o),i.mode&&(a.mode=i.mode),a},lt=(n,t)=>{let e=n.tiles_per_page===6?6:4,i=n.panel?Se(t,n.panel):void 0,s=[{type:_e,path:"home",title:v(t.locale?.language,"home"),cards:[Ei(t,n,i)]}];for(let o of Si(t,n,i)){let l=_i(t,o,n);if(!l.length)continue;let a=$i(t,l,e),d=at(t,o,"temperature"),p=at(t,o,"humidity");for(let c=0;c*e<a.length;c++){let m={type:_e,path:c?`${o}-${c+1}`:o,title:t.areas[o].name,area:o,cards:a.slice(c*e,(c+1)*e)};d&&(m.temperature=d),p&&(m.humidity=p),s.push(m)}}let r={rest_page:n.rest_page==="panel"&&i?"panel":"home",return_home_after:n.return_home_after??wi,hold_scenes:n.hold_scenes??[]};return n.panel&&(r.panel=n.panel),i&&(r.panel_area=i),{title:"WallView",views:s,wallview:r}};var Ee=Y(`${b.cssText}
${X.cssText}
${_`
  :host {
    display: block;
    position: fixed;
    inset: 0;
    overflow: hidden;
    background: var(--wv-surface);
  }
  .bg {
    position: absolute;
    inset: 0;
  }
  .pager {
    position: absolute;
    inset: 0;
    display: flex;
    overflow-x: auto;
    overflow-y: hidden;
    scroll-snap-type: x mandatory;
    overscroll-behavior: contain;
    overflow-anchor: none;
    scrollbar-width: none;
    touch-action: pan-x;
    will-change: transform;
  }
  .pager::-webkit-scrollbar {
    display: none;
  }
  .pager.dim .page > :not(.zone) {
    opacity: 0.42;
    pointer-events: none;
  }
  .page {
    position: relative;
    flex: 0 0 100%;
    height: 100%;
    scroll-snap-align: start;
    scroll-snap-stop: always;
    contain: strict;
  }
  .page.message {
    display: grid;
    place-items: center;
    padding: 24px;
    box-sizing: border-box;
    text-align: center;
    color: var(--wv-text-2);
  }
  .bar {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 52px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: 10px;
    padding: 0 14px 0 2px;
    overflow: hidden;
  }
  .bar .title {
    height: 48px;
    padding: 0 8px 0 12px;
    display: flex;
    align-items: center;
    gap: 4px;
    border: 0;
    border-radius: 14px;
    background: none;
    color: var(--wv-text);
    font: inherit;
    font-size: 18px;
    font-weight: 600;
    margin-right: auto;
    max-width: 100%;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .bar .title svg {
    color: var(--wv-text-2);
    flex: none;
  }
  .bar .temp {
    font-size: 18px;
    font-weight: 600;
    line-height: 52px;
  }
  .bar .time {
    font-size: 16px;
    font-weight: 500;
    color: var(--wv-text-2);
    line-height: 52px;
  }
  .grid {
    position: absolute;
    left: 12px;
    right: 12px;
    top: 52px;
    height: 232px;
    display: grid;
    grid-template-columns: 1fr 1fr;
    grid-template-rows: 1fr 1fr;
    gap: 8px;
  }
  .grid.six {
    grid-template-rows: 1fr 1fr 1fr;
  }
  .home {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 288px;
  }
  .slot {
    min-width: 0;
    min-height: 0;
  }
  .slot[hidden] {
    display: none;
  }
  .zone {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 32px;
  }
  .dots {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 32px;
    display: flex;
    justify-content: center;
    align-items: center;
    gap: 8px;
    pointer-events: none;
  }
  .dots i {
    width: 8px;
    height: 8px;
    border-radius: 4px;
    background: rgba(148, 163, 184, 0.38);
  }
  .dots i.on {
    width: 20px;
    background: var(--wv-primary);
  }
  .dots i.sm {
    width: 5px;
    height: 5px;
  }
  .dots .idx {
    position: absolute;
    right: 16px;
    top: 8px;
    color: var(--wv-text-2);
  }
  .strip {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 52px;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 16px;
    background: rgba(245, 158, 11, 0.14);
    border-bottom: 1px solid rgba(245, 158, 11, 0.35);
    font-size: 14px;
    font-weight: 500;
    color: #fde68a;
    pointer-events: none;
  }
  .strip[hidden] {
    display: none;
  }
`.cssText}`);var Ai=["connected","localize","locale","formatEntityState","formatEntityAttributeValue","formatEntityName"],Mi=(n,t)=>!n||Ai.some(e=>n[e]!==t[e])?!0:n.config?.unit_system!==t.config?.unit_system,Ae=(n,t)=>!n||n.areas!==t.areas||n.devices!==t.devices||n.entities!==t.entities,dt=class{constructor(){this.byEntity=new Map;this.watched=new Map}watch(t){this.unwatch(t);let e=t.entities();this.watched.set(t,e);for(let i of e){let s=this.byEntity.get(i);s||this.byEntity.set(i,s=new Set),s.add(t)}}unwatch(t){for(let e of this.watched.get(t)??[]){let i=this.byEntity.get(e);i?.delete(t),i&&!i.size&&this.byEntity.delete(e)}this.watched.delete(t)}clear(){this.byEntity.clear(),this.watched.clear()}get size(){return this.watched.size}changed(t,e){if(!t||Mi(t,e))return new Set(this.watched.keys());let i=new Set;for(let[s,r]of this.byEntity)if(!(t.states[s]===e.states[s]&&t.entities[s]===e.entities[s]))for(let o of r)i.add(o);return i}};var Ci=["sun","mon","tue","wed","thu","fri","sat"],Me=new Set,O=n=>{if(n!=null)return(Array.isArray(n)?n:[n]).map(String)},Le=n=>{let t=n.entity_id??n.entity;return typeof t=="string"?t:void 0},Re=(n,t)=>{let e=Le(t),i=e?n.states[e]:void 0;if(i){if(typeof t.attribute=="string"){let s=i.attributes[t.attribute];return s==null?void 0:String(s)}return i.state}},Ce=(n,t)=>n.states[t]?.state??t,Te=(n,t)=>{let e=Re(n,t);if(e===void 0)return!1;let i=O(t.state)?.map(r=>Ce(n,r)),s=O(t.state_not)?.map(r=>Ce(n,r));return i&&!i.includes(e)||s&&s.includes(e)?!1:!!(i||s)},ke=(n,t)=>{if(t==null)return;let e=typeof t=="number"?t:Number(n.states[String(t)]?.state??t);return Number.isFinite(e)?e:Number.NaN},Ti=(n,t)=>{let e=Number(Re(n,t));if(!Number.isFinite(e))return!1;let i=ke(n,t.above),s=ke(n,t.below);return!(i===void 0&&s===void 0||i!==void 0&&!(e>i)||s!==void 0&&!(e<s))},He=n=>{let t=/^(\d{1,2}):(\d{2})/.exec(String(n??""));return t?Number(t[1])*60+Number(t[2]):void 0},ki=(n,t)=>{let e=t.getHours()*60+t.getMinutes(),i=He(n.after),s=He(n.before),r=O(n.weekdays);return r?.length&&!r.includes(Ci[t.getDay()])?!1:i!==void 0&&s!==void 0&&i>s?e>=i||e<s:i!==void 0&&e<i||s!==void 0&&e>=s?!1:i!==void 0||s!==void 0||!!r?.length},Hi=(n,t)=>{let e=O(t.locations);if(!e||t.target!==void 0||t.match_mode!==void 0)return;let i=Object.values(n.states).find(s=>s.entity_id.startsWith("person.")&&s.attributes.user_id===n.user?.id);return!!i&&e.includes(i.state)},Nt=n=>{let t=JSON.stringify(n);return Me.has(t)||(Me.add(t),console.warn("WallView: visibility condition not supported on the panel, card hidden",n)),!1},Ot=(n,t,e=new Date)=>(Array.isArray(t)?t:t?[t]:[]).every(s=>ct(n,s,e)),ct=(n,t,e=new Date)=>{if(!t||typeof t!="object")return Nt({value:t});if(t.enabled===!1)return!0;if(!("condition"in t))return Te(n,t);let i=Array.isArray(t.conditions)?t.conditions:[];switch(t.condition){case"state":return Te(n,t);case"numeric_state":return Ti(n,t);case"screen":return typeof t.media_query=="string"&&!!t.media_query&&matchMedia(t.media_query).matches;case"user":return!!n.user&&(O(t.users)??[]).includes(n.user.id);case"time":return ki(t,e);case"location":return Hi(n,t)??Nt(t);case"and":return i.every(s=>ct(n,s,e));case"or":return i.some(s=>ct(n,s,e));case"not":return!i.some(s=>ct(n,s,e));default:return Nt(t)}},Pe=n=>{let t=new Set,e=i=>{if(!i||typeof i!="object")return;if(Array.isArray(i))return i.forEach(e);let s=i,r=Le(s);r&&t.add(r);for(let o of["above","below"])typeof s[o]=="string"&&String(s[o]).includes(".")&&t.add(String(s[o]));for(let o of O(s.state)??[])/^[a-z_]+\.[a-z0-9_]+$/.test(o)&&t.add(o);e(s.conditions)};return e(n),[...t]};var G="0.2.0";var ht="custom:wallview",Li=3e3,Ri=2e3,Dt=3e4,zt={rest_page:"home",return_home_after:120,hold_scenes:[]},Pi=n=>n.startsWith("custom:wallview-")?n.slice(7):void 0,pt=class extends HTMLElement{constructor(){super();this.pages=[];this.index=new dt;this.current=0;this.pendingPage=0;this.settings=zt;this.generatedJson="";this.regenerateTimer=0;this.returnTimer=0;this.disconnectTimer=0;this.lastTouch=Date.now();this.pointerDown=!1;this.pendingCommands=0;this.waitingSince=0;this.ready=!1;this.savedUrl="";this.themed=!1;this.pointerUp=()=>{this.pointerDown=!1,this.touched(),this.wanted&&this.tryWanted()};this.root=this.attachShadow({mode:"open"})}get hass(){return this._hass}set hass(e){let i=this._hass;if(this._hass=e,!!this.pager){i||(this.load(),this.theme()),this.connection(e.connected),this.source?.strategy&&Ae(i,e)&&this.scheduleRegenerate();for(let s of this.index.changed(i,e))s.hass=e;this.updateVisibility(i)}}set panel(e){this._panel=e;let i=String(e?.config?.version??"");if(!i)return;this.versionAtLoad===void 0&&(this.versionAtLoad=i);let s=null;try{s=sessionStorage.getItem("wallview-reload")}catch{s=null}let r=be({builtIn:G,atLoad:this.versionAtLoad,current:i,guard:s});if(r){if(r==="stale-bundle")try{sessionStorage.setItem("wallview-reload",Ht(G,this.versionAtLoad))}catch{return}this.want("reload")}}set route(e){}set narrow(e){}connectedCallback(){if(window.clearTimeout(this.disconnectTimer),this.unmountListener?.(),this.unmountListener=void 0,!this.pager){if(this.savedUrl=ot(location.pathname+location.search),k(h`<style>${Ee}</style>
        <div class="wv-bg bg"></div>
        <div class="pager" id="pager"></div>
        <div class="dots" id="dots"></div>
        <div class="strip" id="strip" hidden>${f("unlink",18)}<span></span></div>`,this.root),this.pager=this.root.getElementById("pager"),this.dots=this.root.getElementById("dots"),this.strip=this.root.getElementById("strip"),this.addEventListener("contextmenu",e=>e.preventDefault()),this.addEventListener("pointerdown",()=>{this.pointerDown=!0,this.touched()}),window.addEventListener("pointerup",this.pointerUp),window.addEventListener("pointercancel",this.pointerUp),this.addEventListener("wallview-pending",e=>{this.pendingCommands=Math.max(0,this.pendingCommands+(e.detail?.delta??0))}),this.pager.addEventListener("click",e=>{e.target.classList.contains("zone")&&this.dispatchEvent(new CustomEvent("wallview-index",{bubbles:!0,composed:!0}))}),"onscrollend"in window)this.pager.addEventListener("scrollend",()=>this.settle());else{let e=0;this.pager.addEventListener("scroll",()=>{window.clearTimeout(e),e=window.setTimeout(()=>this.settle(),120)},{passive:!0})}this._hass&&(this.load(),this.theme())}}disconnectedCallback(){this.observer?.disconnect(),window.clearTimeout(this.regenerateTimer),window.clearTimeout(this.returnTimer),window.removeEventListener("pointerup",this.pointerUp),window.removeEventListener("pointercancel",this.pointerUp),this.unsubscribe?.(),this.unsubscribe=void 0,this.index.clear();for(let r of this.pages)for(let o of r.cards)o.setActive(!1);if(!this.settings.panel||location.pathname.startsWith("/wallview"))return;let e=Date.now(),i=()=>e=Date.now();window.addEventListener("pointerdown",i,{passive:!0}),this.unmountListener=()=>window.removeEventListener("pointerdown",i);let s=()=>{if(location.pathname.startsWith("/wallview"))return this.unmountListener?.();if(Date.now()-e<Dt){this.disconnectTimer=window.setTimeout(s,Dt-(Date.now()-e));return}this.unmountListener?.(),history.pushState(null,"",this.savedUrl),window.dispatchEvent(new CustomEvent("location-changed",{detail:{replace:!1}}))};this.disconnectTimer=window.setTimeout(s,Dt)}touched(){this.lastTouch=Date.now(),window.clearTimeout(this.returnTimer);let e=this.settings.return_home_after;e>0&&(this.returnTimer=window.setTimeout(()=>this.returnToRest(),e*1e3))}returnToRest(){if(this.pointerDown||this.pendingCommands){this.returnTimer=window.setTimeout(()=>this.returnToRest(),5e3);return}history.state?.dialog&&history.back(),this.dispatchEvent(new CustomEvent("wallview-close-overlays",{bubbles:!0,composed:!0}));let e=this.settings.rest_page==="panel"?this.pages.findIndex(i=>i.view.area===this.settings.panel_area):0;this.jump(Math.max(0,e))}jump(e){this.activate(e),requestAnimationFrame(()=>this.pager.scrollTo({left:e*this.pager.clientWidth,behavior:"instant"}))}connection(e){if(window.clearTimeout(this.strip.dataset.timer?Number(this.strip.dataset.timer):0),e){this.strip.hidden=!0,this.pager.classList.remove("dim");return}this.strip.querySelector("span").textContent=v(this._hass?.locale?.language,"connecting"),this.strip.dataset.timer=String(window.setTimeout(()=>{this.strip.hidden=!1,this.pager.classList.add("dim")},2e3))}theme(){if(this.themed||!this._hass)return;this.themed=!0;let e=this._hass.selectedTheme;e?.theme==="default"&&e.dark===!0||this.dispatchEvent(new CustomEvent("settheme",{detail:{theme:"default",dark:!0},bubbles:!0,composed:!0}))}dashboardPath(){let e=location.pathname.split("/").filter(Boolean);return e[0]==="wallview"&&e[1]?e[1]:this._panel?.config?.dashboard}load(){if(this.loading||!this._hass)return;let e=this._hass,i=this.dashboardPath();this.loading=(async()=>{let s={strategy:{type:ht}};if(i){try{s=await e.connection.sendMessagePromise({type:"lovelace/config",url_path:i,force:!1})}catch{s={strategy:{type:ht}}}this.unsubscribe||(this.unsubscribe=await e.connection.subscribeEvents(r=>{r.data?.url_path===i&&this.reloadConfig()},"lovelace_updated"))}this.source=s,this.build(this.generate())})().finally(()=>this.loading=void 0)}reloadConfig(){this.source=void 0,this.want("rebuild")}generate(){let e=this._hass,i=this.source??{strategy:{type:ht}},s=new URLSearchParams(location.search).get("panel")??void 0;return i.strategy?i.strategy.type!==ht?{message:`Strategy ${String(i.strategy.type)} is not supported on the panel`}:lt({...i.strategy,...s?{panel:s}:{}},e):{title:"WallView",views:i.views??[],wallview:{...zt,...i.wallview??{},...s?{panel:s}:{}}}}scheduleRegenerate(){window.clearTimeout(this.regenerateTimer),this.regenerateTimer=window.setTimeout(()=>{(window.requestIdleCallback??(i=>window.setTimeout(i,0)))(()=>{let i=this.generate();JSON.stringify(i)!==this.generatedJson&&this.want("rebuild")})},Ri)}want(e){this.wanted!=="reload"&&(this.wanted=e),this.waitingSince||(this.waitingSince=Date.now()),this.tryWanted()}tryWanted(){if(!this.wanted)return;if(!ye({now:Date.now(),lastTouch:this.lastTouch,pointerDown:this.pointerDown,overlayOpen:!!this.root.querySelector(".overlay.open"),intercomOpen:!1,pendingCommands:this.pendingCommands,displayOff:!1,waitingSince:this.waitingSince})){window.setTimeout(()=>this.tryWanted(),5e3);return}let i=this.wanted;if(this.wanted=void 0,this.waitingSince=0,i==="reload"){history.state?.dialog&&history.back(),history.replaceState(history.state,"",ot(location.pathname+location.search+location.hash)),location.reload();return}if(!this.source)return this.load();this.build(this.generate())}build(e){let i=this._hass,s=this.pages[this.current]?.view.area;if(this.observer?.disconnect(),this.index.clear(),this.pages=[],this.pager.replaceChildren(),"message"in e){this.pager.innerHTML='<section class="page message"></section>',this.pager.firstElementChild.textContent=e.message,this.signalReady();return}this.generatedJson=JSON.stringify(e),this.settings={...zt,...e.wallview};let r=e.views.filter(l=>this.viewVisible(i,l));this.observer=new IntersectionObserver(l=>{for(let a of l)a.isIntersecting&&a.intersectionRatio>=.5&&(this.pendingPage=Number(a.target.dataset.index))},{root:this.pager,threshold:[.5]}),r.forEach((l,a)=>{let d=this.createPage(l,a);this.pages.push(d),this.pager.append(d.element),this.observer.observe(d.element)}),this.renderDots();let o=s?this.pages.findIndex(l=>l.view.area===s):0;this.current=-1,this.jump(Math.max(0,o)),this.touched(),this.signalReady()}viewVisible(e,i){let s=i.visible;return s===void 0||s===!0?!0:s===!1?!1:Array.isArray(s)?s.some(r=>r.user===e.user?.id):!0}createPage(e,i){let s=this._hass,r=document.createElement("section");r.className="page",r.dataset.index=String(i);let o=e.cards.length===1&&e.cards[0].type==="custom:wallview-home",l=[],a=[];if(!o){let c=document.createElement("div");c.className="bar",k(this.barTemplate(e),c),r.append(c)}let d=document.createElement("div");d.className=o?"home":`grid${e.cards.length>4?" six":""}`;for(let c of e.cards){let m=document.createElement("div");m.className="slot";let u=this.createCard(c,e);l.push(u),a.push({slot:m,card:u,visibility:c.visibility}),m.append(u),d.append(m)}r.append(d);let p=document.createElement("div");p.className="zone",r.append(p);for(let c of a)c.slot.hidden=!Ot(s,c.visibility);return{view:e,element:r,cards:l,slots:a}}barTemplate(e){let i=this._hass,s=e.temperature?i.states[e.temperature]:void 0,r=e.humidity?i.states[e.humidity]:void 0,o=(d,p)=>new Intl.NumberFormat(i.locale.language,{maximumFractionDigits:p,minimumFractionDigits:p}).format(Number(d)),l=s&&Number.isFinite(Number(s.state))?`${o(s.state,1)}°`:r&&Number.isFinite(Number(r.state))?`${o(r.state,0)} %`:"",a=new Intl.DateTimeFormat(i.locale.language,{hour:"numeric",minute:"2-digit",hour12:i.locale.time_format==="12"}).format(new Date);return h`<button class="title" data-index-open>${e.title}${f("chevdown",16)}</button><span class="temp">${l}</span><span class="time">${a}</span>`}createCard(e,i){let s=Pi(String(e.type??"")),r=s&&customElements.get(s)?document.createElement(s):document.createElement("wallview-unsupported");r.areaName=i.area?this._hass?.areas[i.area]?.name:void 0;try{r.setConfig(e)}catch(o){let l=document.createElement("wallview-unsupported");return l.setConfig({type:"error",message:String(o.message??o)}),l}return r}settle(){this.pendingPage!==this.current&&this.activate(this.pendingPage)}activate(e){let i=this._hass;if(!i||!this.pages.length)return;let s=new Set([e-1,e,e+1]);this.settings.rest_page==="home"&&s.add(0),this.index.clear(),this.pages.forEach((r,o)=>{let l=s.has(o);for(let a of r.cards)a.setActive(o===e),l&&(this.index.watch(a),a.hass!==i&&(a.hass=i));if(l&&r.view.cards[0]?.type!=="custom:wallview-home"){let a=r.element.querySelector(".bar");a&&k(this.barTemplate(r.view),a)}}),this.current=e,this.pendingPage=e,this.renderDots()}updateVisibility(e){let i=this._hass;for(let s of this.pages)for(let r of s.slots){if(!r.visibility)continue;let o=Pe(r.visibility);e&&o.every(l=>e.states[l]===i.states[l])||(r.slot.hidden=!Ot(i,r.visibility))}}renderDots(){let e=this.pages.length,i=Math.max(0,Math.min(this.current-3,e-7)),s=Array.from({length:Math.min(7,e)},(r,o)=>i+o);k(h`${s.map(r=>h`<i class=${r===this.current?"on":r===i&&i>0||r===i+6&&i+7<e?"sm":""}></i>`)}<span class="idx">${f("grid",16)}</span>`,this.dots)}signalReady(){if(this.ready)return;this.ready=!0,Promise.race([document.fonts.load('16px "WallView Inter"'),new Promise(i=>window.setTimeout(i,Li))]).catch(()=>{}).then(()=>requestAnimationFrame(()=>requestAnimationFrame(()=>{let i=ot(location.pathname+location.search+location.hash);history.replaceState(history.state,"",i+rt)})))}};var ut=class extends HTMLElement{static async generate(t,e){return lt(t,e)}};var gt=class extends x{constructor(){super(...arguments);this.cards=[];this.badges=[];this.isStrategy=!1;this.narrow=!1}static{this.styles=[b,X,_`
      :host {
        display: block;
        padding: 16px 0;
      }
      .screen {
        position: relative;
        width: 320px;
        height: 320px;
        margin: 0 auto;
        border-radius: 8px;
        overflow: hidden;
      }
      .bar {
        position: absolute;
        left: 0;
        right: 0;
        top: 0;
        height: 52px;
        display: flex;
        align-items: center;
        padding: 0 14px;
        font-size: 18px;
        font-weight: 600;
      }
      .grid {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 52px;
        height: 232px;
        display: grid;
        grid-template-columns: 1fr 1fr;
        grid-auto-rows: 112px;
        gap: 8px;
      }
      .home {
        position: absolute;
        inset: 0;
      }
      .mark {
        position: relative;
      }
      .mark::after {
        content: attr(data-label);
        position: absolute;
        left: 6px;
        bottom: 6px;
        padding: 2px 6px;
        border-radius: 6px;
        background: rgba(245, 158, 11, 0.9);
        color: #1f1300;
        font-size: 11px;
        font-weight: 600;
      }
      .add {
        display: flex;
        justify-content: center;
        margin-top: 12px;
      }
      .add button {
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 8px 16px;
        border-radius: 18px;
        border: 1px solid var(--wv-card-line);
        background: var(--wv-card);
        color: var(--wv-text);
        font: inherit;
      }
      .edit .grid {
        position: static;
        height: auto;
        padding: 52px 12px 12px;
      }
      .edit.screen {
        height: auto;
        min-height: 320px;
      }
    `]}static get properties(){return{hass:{attribute:!1},lovelace:{attribute:!1},cards:{attribute:!1},isStrategy:{attribute:!1}}}setConfig(e){this.config=e}wrap(e,i){let s=String(e.config?.type??e.getAttribute("type")??""),l=(e._element??e.firstElementChild??e).localName?.startsWith("wallview-")||s.startsWith("custom:wallview-")?"":v(this.hass?.locale?.language,"not_on_panel");if(!this.lovelace?.editMode||this.isStrategy)return h`<div class=${l?"mark":""} data-label=${l}>${e}</div>`;let a=document.createElement("hui-card-options");return a.hass=this.hass,a.lovelace=this.lovelace,a.path=[...this.path??[this.index??0],"cards",i],e.preview=!0,a.appendChild(e),h`<div class=${l?"mark":""} data-label=${l}>${a}</div>`}addCard(){this.dispatchEvent(new CustomEvent("ll-create-card",{detail:{path:[...this.path??[this.index??0],"cards"]},bubbles:!0,composed:!0}))}render(){if(!this.config)return g;let e=!!this.lovelace?.editMode&&!this.isStrategy,i=this.config.cards?.length===1&&this.config.cards[0].type==="custom:wallview-home";return h`<div class="screen wv-bg${e?" edit":""}">
        ${i?h`<div class="home">${this.cards.map((s,r)=>this.wrap(s,r))}</div>`:h`<div class="bar">${this.config.title}</div><div class="grid">${this.cards.map((s,r)=>this.wrap(s,r))}</div>`}
      </div>
      ${e?h`<div class="add"><button @click=${this.addCard}>${f("plus",18)}${this.hass?.localize("ui.panel.lovelace.editor.edit_card.add")||"Add card"}</button></div>`:g}`}};var H=(n,t)=>{customElements.get(n)||customElements.define(n,t)};H("wallview-tile",nt);H("wallview-group",et);H("wallview-home",it);H("wallview-unsupported",st);H("wallview-view",gt);H("wallview-panel",pt);H("ll-strategy-dashboard-wallview",ut);var D=window;D.customCards??=[];for(let n of[{type:"wallview-tile",name:"WallView tile",description:"A tile for one entity, sized for the WallView panel"},{type:"wallview-group",name:"WallView group",description:"Several lights or blinds as one tile"},{type:"wallview-home",name:"WallView home",description:"Clock, home values, status and scenes"}])D.customCards.some(t=>t.type===n.type)||D.customCards.push(n);D.customStrategies??=[];D.customStrategies.some(n=>n.type==="wallview")||D.customStrategies.push({type:"wallview",strategyType:"dashboard",name:"WallView",description:`Pages for the WallView panel, built from areas (${G})`});we(import.meta.url);
/*! Bundled license information:

@lit/reactive-element/css-tag.js:
  (**
   * @license
   * Copyright 2019 Google LLC
   * SPDX-License-Identifier: BSD-3-Clause
   *)

@lit/reactive-element/reactive-element.js:
lit-html/lit-html.js:
lit-element/lit-element.js:
  (**
   * @license
   * Copyright 2017 Google LLC
   * SPDX-License-Identifier: BSD-3-Clause
   *)

lit-html/is-server.js:
  (**
   * @license
   * Copyright 2022 Google LLC
   * SPDX-License-Identifier: BSD-3-Clause
   *)
*/
