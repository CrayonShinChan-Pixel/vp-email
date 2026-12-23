"use client";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTheme } from "next-themes";
import { Archive, ArchiveRestore, Check, ChevronDown, ChevronLeft, ArrowLeft, Clock, Copy, File, Globe, Inbox, Mail, MailOpen, Menu, Moon, MoreHorizontal, Paperclip, PenLine, Plus, RefreshCw, Search, Send, Settings, SlidersHorizontal, Star, Sun, Trash2, X, LogOut, KeyRound } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Badge } from "@/components/ui/badge";
import { Separator } from "@/components/ui/separator";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { api, setUnauthorizedHandler, type Account, type Domain, type Email, type FolderInfo, type LabelInfo, type OAuthStatus, type VerifyItem } from "@/lib/api";
import { cn } from "@/lib/utils";

const ICONS: Record<string, React.ReactNode> = {
  inbox: <Inbox className="size-4" />, starred: <Star className="size-4" />,
  drafts: <File className="size-4" />, sent: <Send className="size-4" />,
  archive: <Archive className="size-4" />, snoozed: <Clock className="size-4" />,
  trash: <Trash2 className="size-4" />, spam: <Mail className="size-4" />,
};
const FALLBACK_FOLDERS: FolderInfo[] = [["inbox","收件箱"],["starred","星标邮件"],["drafts","草稿箱"],["sent","已发送"],["archive","已归档"],["snoozed","稍后提醒"],["trash","已删除"],["spam","垃圾邮件"]].map(([key,name])=>({key,name,count:0,unread:0}));
const FALLBACK_LABELS: LabelInfo[] = [
  {key:"personal",name:"个人",color:"#22c55e",count:0},{key:"spam",name:"垃圾邮件",color:"#ef4444",count:0},
  {key:"work",name:"工作",color:"#3b82f6",count:0},{key:"archived",name:"已存档",color:"#6b7280",count:0},
  {key:"important",name:"重要",color:"#f97316",count:0}];
const SELECT_CLS="h-10 transition-colors rounded-lg border border-input bg-background px-2.5 text-sm text-foreground outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50";
const PROVIDERS:Record<string,{name:string;imap_host:string;imap_port:number;imap_ssl:boolean;smtp_host:string;smtp_port:number;smtp_security:string;hint:string}>={
  outlook:{name:"Outlook",imap_host:"outlook.office365.com",imap_port:993,imap_ssl:true,smtp_host:"smtp.office365.com",smtp_port:587,smtp_security:"starttls",hint:"用应用密码（不是登录密码）：Microsoft 账户 → 安全 → 高级安全选项 → 应用密码；并在 Outlook 网页版 设置 → 邮件 → 同步电子邮件 中开启 IMAP。"},
  gmail:{name:"Gmail",imap_host:"imap.gmail.com",imap_port:993,imap_ssl:true,smtp_host:"smtp.gmail.com",smtp_port:465,smtp_security:"ssl",hint:"用应用专用密码（不是登录密码）：Google 账户需先开启两步验证，再到 应用专用密码 页面生成；在 Gmail 设置 → 查看所有设置 → 转发和 POP/IMAP 中启用 IMAP。"},
  qq:{name:"QQ 邮箱",imap_host:"imap.qq.com",imap_port:993,imap_ssl:true,smtp_host:"smtp.qq.com",smtp_port:465,smtp_security:"ssl",hint:"用授权码（不是 QQ 密码）：QQ 邮箱网页版 设置 → 账户 → POP3/IMAP/SMTP 服务，开启 IMAP/SMTP 后按提示生成授权码。"},
  "163":{name:"163 邮箱",imap_host:"imap.163.com",imap_port:993,imap_ssl:true,smtp_host:"smtp.163.com",smtp_port:465,smtp_security:"ssl",hint:"用授权码（不是登录密码）：163 邮箱网页版 设置 → POP3/SMTP/IMAP，开启 IMAP 服务后新增授权码。"},
  custom:{name:"自定义",imap_host:"",imap_port:993,imap_ssl:true,smtp_host:"",smtp_port:465,smtp_security:"ssl",hint:"填服务商提供的 IMAP/SMTP 服务器；密码一般用授权码或应用专用密码，不要用登录密码。"},
};
const PROVIDER_NAME:Record<string,string>={outlook:"Outlook",gmail:"Gmail",qq:"QQ",163:"163",custom:"外部"};
function fmtDate(s:string){const d=new Date(s);return d.toDateString()===new Date().toDateString()?d.toLocaleTimeString("zh-CN",{hour:"2-digit",minute:"2-digit"}):`${d.getMonth()+1}月${d.getDate()}日`;}

export default function MailPage(){
  const {resolvedTheme,setTheme}=useTheme();
  const [folders,setFolders]=useState(FALLBACK_FOLDERS);
  const [labels,setLabels]=useState(FALLBACK_LABELS);
  const [view,setView]=useState<{type:"folder"|"label";key:string;name:string}>({type:"folder",key:"inbox",name:"收件箱"});
  const [emails,setEmails]=useState<Email[]>([]);
  const [selected,setSelected]=useState<Email|null>(null);
  const [tab,setTab]=useState("all");
  const [query,setQuery]=useState("");
  const [collapsed,setCollapsed]=useState(false);
  const [foldersOpen,setFoldersOpen]=useState(true);
  const [labelsOpen,setLabelsOpen]=useState(true);
  const [composeOpen,setComposeOpen]=useState(false);
  const [drawerOpen,setDrawerOpen]=useState(false);
  const [form,setForm]=useState({to_addr:"",subject:"",body:""});
  const [accounts,setAccounts]=useState<Account[]>([]);
  const [accountId,setAccountId]=useState<string>("");
  const [domains,setDomains]=useState<Domain[]>([]);
  const [settingsOpen,setSettingsOpen]=useState(false);
  const [settingsTab,setSettingsTab]=useState<"login"|"domains"|"accounts"|"external">("login");
  const openSettings=(tab:"login"|"domains"|"accounts"|"external"="login")=>{setDrawerOpen(false);setSettingsTab(tab);setSettingsOpen(true);};
  const [newDomain,setNewDomain]=useState("");
  const [newLocal,setNewLocal]=useState("");
  const [newPassword,setNewPassword]=useState("");
  const [newAccountDomain,setNewAccountDomain]=useState("");
  const [verifyResults,setVerifyResults]=useState<Record<string,VerifyItem[]>>({});
  const [settingsMsg,setSettingsMsg]=useState("");
  const [copied,setCopied]=useState("");
  const [extProvider,setExtProvider]=useState("qq");
  const [extForm,setExtForm]=useState({address:"",password:"",imap_host:PROVIDERS.qq.imap_host,imap_port:"993",imap_ssl:true,smtp_host:PROVIDERS.qq.smtp_host,smtp_port:"465",smtp_security:"ssl"});
  const [extBusy,setExtBusy]=useState(false);
  const [syncingId,setSyncingId]=useState("");
  const [oauthStatus,setOauthStatus]=useState<OAuthStatus|null>(null);
  const [oauthBusy,setOauthBusy]=useState("");
  const currentAccount=accounts.find(a=>a.id===accountId);
  // 系统登录：undefined=正在确认登录状态，null=未登录（显示登录页），string=已登录管理员用户名
  const [authUser,setAuthUser]=useState<string|null|undefined>(undefined);
  const [loginForm,setLoginForm]=useState({username:"",password:""});
  const [loginError,setLoginError]=useState("");
  const [loginBusy,setLoginBusy]=useState(false);
  const [pwForm,setPwForm]=useState({old_password:"",new_password:""});
  const [pwBusy,setPwBusy]=useState(false);
  const oauthHandled=useRef(false);
  const [error,setError]=useState("");
  const [loading,setLoading]=useState(false);
  const refreshMeta=useCallback(async()=>{try{const[f,l,acc,dom]=await Promise.all([api.folders(accountId||undefined),api.labels(accountId||undefined),api.accounts(),api.domains()]);setFolders(f);setLabels(l);setAccounts(acc);setDomains(dom);setError("");}catch{setError("连不上后端，请先启动 Rust 服务（见 README）");}},[accountId]);
  const load=useCallback(async()=>{setLoading(true);try{setEmails(await api.emails({account_id:accountId||undefined,folder:view.type==="folder"&&view.key!=="starred"?view.key:undefined,starred:view.key==="starred",label:view.type==="label"?view.key:undefined,unread:tab==="unread",q:query||undefined}));setError("");}catch{setError("连不上后端，请先启动 Rust 服务（见 README）");}setLoading(false);},[view,tab,query,accountId]);
  useEffect(()=>{if(authUser)refreshMeta();},[refreshMeta,authUser]);
  useEffect(()=>{if(!accountId&&accounts.length>0){setAccountId((accounts.find(a=>!a.is_demo)??accounts[0]).id);}},[accounts,accountId]);
  useEffect(()=>{if(!authUser)return;const t=setTimeout(load,query?300:0);return()=>clearTimeout(t);},[load,query,authUser]);
  useEffect(()=>{if(settingsOpen){api.oauthStatus().then(setOauthStatus).catch(()=>setOauthStatus(null));}},[settingsOpen]);
  useEffect(()=>{if(!authUser||oauthHandled.current)return;oauthHandled.current=true;const params=new URLSearchParams(window.location.search);const oauth=params.get("oauth");if(!oauth)return;
    if(oauth==="success"){const address=params.get("address")??"";const inserted=params.get("inserted");const message=params.get("message");
      setSettingsMsg(message??`OAuth 登录成功，${address} 已接入，同步了 ${inserted??"0"} 封新邮件。`);
      const accountIdParam=params.get("account_id");if(accountIdParam)setAccountId(accountIdParam);
    }else{setSettingsMsg(`OAuth 登录失败：${params.get("message")??"未知错误"}`);}
    setSettingsTab("external");setSettingsOpen(true);
    window.history.replaceState(null,"",window.location.pathname);
    refreshMeta();load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  },[authUser]);
  useEffect(()=>{
    setUnauthorizedHandler(()=>setAuthUser(null));
    api.me().then(u=>setAuthUser(u.username)).catch(e=>{
      setAuthUser(null);
      if(e instanceof TypeError)setLoginError("连不上后端，请先启动 Rust 服务（见 README）");
    });
    return()=>setUnauthorizedHandler(null);
  },[]);
  async function submitLogin(e:React.FormEvent){e.preventDefault();setLoginBusy(true);setLoginError("");
    try{const u=await api.login(loginForm.username.trim(),loginForm.password);
      setAuthUser(u.username);setLoginForm(f=>({...f,password:""}));
    }catch(err){setLoginError(err instanceof TypeError?"连不上后端，请先启动 Rust 服务（见 README）":err instanceof Error?err.message:"登录失败");}
    setLoginBusy(false);}
  async function logout(){try{await api.logout();}catch{/* session 已失效也照样回登录页 */}
    setAuthUser(null);setEmails([]);setSelected(null);setSettingsOpen(false);setDrawerOpen(false);}
  async function changePassword(){setPwBusy(true);
    try{await api.changePassword(pwForm.old_password,pwForm.new_password);
      setPwForm({old_password:"",new_password:""});
      setSettingsMsg("管理员密码已修改，其他设备的登录已失效。");
    }catch(err){setSettingsMsg(err instanceof Error?err.message:"改密码失败");}
    setPwBusy(false);}
  const labelMap=useMemo(()=>Object.fromEntries(labels.map(l=>[l.key,l])),[labels]);
  async function act(fn:()=>Promise<unknown>){await fn();await Promise.all([load(),refreshMeta()]);}
  async function openEmail(e:Email){setSelected(e);if(!e.is_read){const u=await api.patch(e.id,{is_read:true}).catch(()=>e);setSelected(u);setEmails(xs=>xs.map(x=>x.id===e.id?u:x));refreshMeta();}}
  async function submitCompose(draft:boolean){try{const sent=await api.compose({...form,draft,from_account_id:accountId||undefined});setComposeOpen(false);setForm({to_addr:"",subject:"",body:""});await Promise.all([load(),refreshMeta()]);if(sent.delivery_status==="failed")setError(`发送失败：${sent.delivery_error}（已存入已发送，可查看详情）`);}catch(e){setError(e instanceof Error?e.message:"发送失败");}}
  async function copyText(text:string,key:string){await navigator.clipboard?.writeText(text);setCopied(key);setTimeout(()=>setCopied(""),1500);}
  async function addDomain(){try{const d=await api.createDomain(newDomain.trim());setNewDomain("");setSettingsMsg(`域名 ${d.name} 已添加，按下方清单去 DNS 服务商添加解析记录，然后点「验证解析」。`);await refreshMeta();}catch(e){setSettingsMsg(e instanceof Error?e.message:"添加域名失败");}}
  async function addAccount(){try{const a=await api.createAccount({domain_id:newAccountDomain||domains[0]?.id||"",local_part:newLocal.trim(),password:newPassword});setNewLocal("");setNewPassword("");setSettingsMsg(`邮箱账号 ${a.address} 已创建，可以收发信了。`);await refreshMeta();}catch(e){setSettingsMsg(e instanceof Error?e.message:"创建账号失败");}}
  function pickProvider(key:string){setExtProvider(key);const p=PROVIDERS[key];setExtForm(f=>({...f,imap_host:p.imap_host,imap_port:String(p.imap_port),imap_ssl:p.imap_ssl,smtp_host:p.smtp_host,smtp_port:String(p.smtp_port),smtp_security:p.smtp_security}));}
  async function addExternal(){setExtBusy(true);try{const r=await api.createExternalAccount({provider:extProvider,address:extForm.address.trim(),password:extForm.password,imap_host:extForm.imap_host.trim(),imap_port:Number(extForm.imap_port)||993,imap_ssl:extForm.imap_ssl,smtp_host:extForm.smtp_host.trim(),smtp_port:Number(extForm.smtp_port)||465,smtp_security:extForm.smtp_security});setExtForm(f=>({...f,password:""}));setAccountId(r.account.id);setSettingsMsg(r.sync?`外部邮箱 ${r.account.address} 已接入，同步了 ${r.sync.inserted} 封新邮件（共拉取 ${r.sync.fetched} 封）。`:`外部邮箱 ${r.account.address} 已接入，但首次同步失败：${r.sync_error}`);await refreshMeta();await load();}catch(e){setSettingsMsg(e instanceof Error?`接入失败：${e.message}`:"接入失败");}setExtBusy(false);}
  async function syncExternal(id:string){setSyncingId(id);try{const r=await api.syncAccount(id);setSettingsMsg(`同步完成：拉取 ${r.fetched} 封，新增 ${r.inserted} 封，跳过已存在 ${r.skipped} 封。`);await Promise.all([load(),refreshMeta()]);}catch(e){setSettingsMsg(e instanceof Error?`同步失败：${e.message}`:"同步失败");}setSyncingId("");}
  async function oauthLogin(provider:string){setOauthBusy(provider);try{const r=await api.oauthStart(provider);window.location.href=r.url;}catch(e){setSettingsMsg(e instanceof Error?e.message:"OAuth 登录失败");setOauthBusy("");}}
  async function verifyDomain(id:string){setSettingsMsg("正在查 DNS…");try{const r=await api.verifyDomain(id);setVerifyResults(v=>({...v,[id]:r}));setSettingsMsg(r.every(x=>x.ok)?"全部解析已生效，可以正常收发信了。":"还有记录未生效，解析生效需要时间，稍后再验证。");}catch(e){setSettingsMsg(e instanceof Error?e.message:"验证失败");}}

  const navContent=(mobile:boolean)=>{
    const isCollapsed=mobile?false:collapsed;
    const navigate=(v:{type:"folder"|"label";key:string;name:string})=>{setView(v);setSelected(null);setDrawerOpen(false);};
    return (<>

      <div className={cn("flex items-center gap-2 px-3 pt-3",isCollapsed&&"flex-col px-1")}>
        <div className="flex size-7 items-center justify-center rounded-full bg-foreground text-background"><Mail className="size-4"/></div>
        {!isCollapsed&&<span className="font-semibold">冰美式</span>}
        <div className={cn("flex",isCollapsed?"flex-col":"ml-auto")}>
          <Button variant="ghost" size="icon-sm" aria-label="切换主题" onClick={()=>setTheme(resolvedTheme==="dark"?"light":"dark")}>{resolvedTheme==="dark"?<Sun className="size-4"/>:<Moon className="size-4"/>}</Button>
          <Button variant="ghost" size="icon-sm" aria-label="设置" onClick={()=>openSettings()}><Settings className="size-4"/></Button>
        </div>
      </div>
      {!isCollapsed&&(
        <div className="flex items-center gap-1 px-3 pt-3">
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="outline" className="min-w-0 flex-1 justify-start"><Mail className="size-3.5 shrink-0"/><span className="truncate">{currentAccount?.address??"暂无账号"}</span><ChevronDown className="ml-auto size-3.5 shrink-0"/></Button>}/>
            <DropdownMenuContent>
              {accounts.map(a=>(
                <DropdownMenuItem key={a.id} onClick={()=>{setAccountId(a.id);setSelected(null);setDrawerOpen(false);}}>
                  {a.id===accountId&&<Check className="size-3.5"/>}{a.address}{a.is_demo&&<span className="text-xs text-muted-foreground">演示</span>}{a.kind==="external"&&<span className="text-xs text-muted-foreground">{PROVIDER_NAME[a.provider]??"外部"}{a.auth_type==="oauth"?" OAuth":""}</span>}
                </DropdownMenuItem>))}
              <DropdownMenuItem onClick={()=>openSettings("domains")}><Plus className="size-3.5"/>添加域名 / 接入外部邮箱</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <Button variant="outline" size="icon" aria-label="复制邮箱地址" onClick={()=>currentAccount&&copyText(currentAccount.address,"account")}>{copied==="account"?<Check className="size-3.5"/>:<Copy className="size-3.5"/>}</Button>
        </div>)}
      <div className="px-3 pt-3"><Button className="w-full" onClick={()=>{setDrawerOpen(false);setComposeOpen(true);}}><PenLine className="size-4"/>{!isCollapsed&&"写邮件"}</Button></div>
      <ScrollArea className="min-h-0 flex-1 px-2 py-3">
        {!isCollapsed&&<p className="px-2 pb-1 text-xs text-muted-foreground">邮件</p>}
        {folders.map(f=>(
          <button key={f.key} onClick={()=>navigate({type:"folder",key:f.key,name:f.name})}
            className={cn("flex w-full items-center gap-2 h-10 rounded-lg px-2 text-sm transition-colors hover:bg-muted",view.type==="folder"&&view.key===f.key&&"bg-muted font-medium")}>
            {ICONS[f.key]}{!isCollapsed&&<span className="flex-1 text-left">{f.name}</span>}
            {!isCollapsed&&f.unread>0&&<Badge variant="secondary">{f.unread}</Badge>}
            {!isCollapsed&&f.unread===0&&f.count>0&&<span className="text-xs text-muted-foreground">{f.count}</span>}
          </button>))}
        {!isCollapsed&&(<>
          <button className="mt-4 flex h-10 w-full items-center px-2 text-xs text-muted-foreground" onClick={()=>setFoldersOpen(!foldersOpen)}>
            <ChevronDown className={cn("size-3 transition-transform",!foldersOpen&&"-rotate-90")}/>文件夹<span className="ml-auto text-sm">+</span></button>
          {foldersOpen&&<p className="anim-fade px-2 py-1 text-sm text-muted-foreground">暂无自定义文件夹</p>}
          <button className="mt-4 flex h-10 w-full items-center px-2 text-xs text-muted-foreground" onClick={()=>setLabelsOpen(!labelsOpen)}>
            <ChevronDown className={cn("size-3 transition-transform",!labelsOpen&&"-rotate-90")}/>标签<span className="ml-auto text-sm">+</span></button>
          {labelsOpen&&labels.map(l=>(
            <button key={l.key} onClick={()=>navigate({type:"label",key:l.key,name:l.name})}
              className={cn("flex w-full items-center gap-2 h-10 rounded-lg px-2 text-sm transition-colors hover:bg-muted",view.type==="label"&&view.key===l.key&&"bg-muted font-medium")}>
              <span className="size-2 rounded-full" style={{background:l.color}}/><span className="flex-1 text-left">{l.name}</span>
              {l.count>0&&<span className="text-xs text-muted-foreground">{l.count}</span>}
            </button>))}
        </>)}
      </ScrollArea>
      <div className="flex shrink-0 items-center gap-2 border-t px-3 py-2.5">
        {!isCollapsed&&<span className="min-w-0 flex-1 truncate text-sm text-muted-foreground">{authUser}</span>}
        <Button variant="ghost" size={isCollapsed?"icon-sm":"sm"} aria-label="退出登录" onClick={logout}>
          <LogOut className="size-4"/>{!isCollapsed&&"退出登录"}</Button>
      </div>
      <button className={cn("h-10 shrink-0 items-center gap-1 border-t px-3 text-sm text-muted-foreground hover:bg-muted",mobile?"hidden":"flex")} onClick={()=>setCollapsed(!collapsed)}>
        <ChevronLeft className={cn("size-4 transition-transform",isCollapsed&&"rotate-180")}/>{!isCollapsed&&"收起导航栏"}
      </button>
    </>);};

  if(authUser===undefined)return(
    <div className="anim-fade flex h-dvh w-full flex-col items-center justify-center gap-3 bg-background text-foreground">
      <div className="flex size-12 items-center justify-center rounded-full bg-foreground text-background"><Mail className="size-6"/></div>
      <p className="text-sm text-muted-foreground">正在确认登录状态…</p>
    </div>);
  if(authUser===null)return(
    <div className="relative flex h-dvh w-full items-center justify-center bg-background px-4 text-foreground">
      <Button variant="ghost" size="icon-sm" aria-label="切换主题" className="absolute top-3 right-3"
        onClick={()=>setTheme(resolvedTheme==="dark"?"light":"dark")}>{resolvedTheme==="dark"?<Sun className="size-4"/>:<Moon className="size-4"/>}</Button>
      <form onSubmit={submitLogin} className="anim-view w-full max-w-sm">
        <div className="mb-6 flex flex-col items-center gap-2 text-center">
          <div className="flex size-12 items-center justify-center rounded-full bg-foreground text-background"><Mail className="size-6"/></div>
          <h1 className="text-xl font-semibold">冰美式</h1>
          <p className="text-sm text-muted-foreground">登录邮箱系统</p>
        </div>
        <div className="space-y-3">
          <label className="block text-xs text-muted-foreground">账号
            <Input className="mt-1" placeholder="管理员账号" autoComplete="username" autoFocus
              value={loginForm.username} onChange={e=>setLoginForm({...loginForm,username:e.target.value})}/></label>
          <label className="block text-xs text-muted-foreground">密码
            <Input className="mt-1" type="password" placeholder="密码" autoComplete="current-password"
              value={loginForm.password} onChange={e=>setLoginForm({...loginForm,password:e.target.value})}/></label>
          {loginError&&<p className="anim-toast rounded-md bg-destructive/10 px-3 py-2 text-sm text-destructive">{loginError}</p>}
          <Button type="submit" className="w-full" disabled={loginBusy||!loginForm.username.trim()||!loginForm.password}>
            {loginBusy?"登录中…":"登录"}</Button>
        </div>
      </form>
    </div>);
  if(settingsOpen){
    const SETTINGS_TABS=[
          {key:"login",name:"系统登录",icon:<KeyRound className="size-4"/>},
          {key:"domains",name:"域名",icon:<Globe className="size-4"/>},
          {key:"accounts",name:"邮箱账号",icon:<Mail className="size-4"/>},
          {key:"external",name:"外部邮箱",icon:<MailOpen className="size-4"/>},
    ] as const;
    return(
    <div className="anim-view flex h-dvh w-full flex-col overflow-hidden bg-background text-foreground">
      <header className="flex items-center gap-2 border-b px-3 py-2 md:px-4">
        <Button variant="ghost" size="sm" onClick={()=>setSettingsOpen(false)}><ArrowLeft className="size-4"/>返回邮箱</Button>
        <h1 className="text-base font-semibold">设置</h1>
        <Button variant="ghost" size="icon-sm" aria-label="切换主题" className="ml-auto" onClick={()=>setTheme(resolvedTheme==="dark"?"light":"dark")}>{resolvedTheme==="dark"?<Sun className="size-4"/>:<Moon className="size-4"/>}</Button>
      </header>
      <nav className="flex max-w-full gap-1 overflow-x-auto border-b px-3 py-2 [-webkit-overflow-scrolling:touch] md:hidden">
        {SETTINGS_TABS.map(t=>(
          <Button key={t.key} size="sm" variant={settingsTab===t.key?"default":"outline"} className="min-w-0 flex-1 px-0.5 text-[13px] min-[420px]:px-1 min-[420px]:text-sm" onClick={()=>setSettingsTab(t.key)}><span className="hidden min-[420px]:inline-flex">{t.icon}</span><span className="whitespace-nowrap">{t.name}</span></Button>))}
      </nav>
      <div className="flex min-h-0 flex-1">
        <aside className="hidden w-56 shrink-0 flex-col gap-1 border-r p-3 md:flex">
          {SETTINGS_TABS.map(t=>(
            <button key={t.key} onClick={()=>setSettingsTab(t.key)}
              className={cn("flex w-full items-center gap-2 h-10 rounded-lg px-3 text-left text-sm transition-colors hover:bg-muted",settingsTab===t.key&&"bg-muted font-medium")}>
              {t.icon}{t.name}
            </button>))}
        </aside>
        <main className="min-w-0 flex-1 overflow-y-auto">
          <div key={settingsTab} className="anim-view mx-auto w-full max-w-3xl space-y-6 px-4 py-5 md:px-6 md:py-6">
            {settingsMsg&&<p key={settingsMsg} className="anim-toast rounded-md bg-muted px-3 py-2 text-sm [overflow-wrap:anywhere]">{settingsMsg}</p>}
            {settingsTab==="login"&&(<>
  <section>
    <h3 className="mb-2 flex items-center gap-2 text-sm font-semibold"><KeyRound className="size-4"/>系统登录</h3>
    <p className="mb-2 text-xs text-muted-foreground">当前管理员：{authUser}。修改密码后，其他设备的登录会失效。</p>
    <div className="flex flex-col gap-2 sm:flex-row">
      <Input type="password" placeholder="旧密码" autoComplete="current-password" value={pwForm.old_password} onChange={e=>setPwForm({...pwForm,old_password:e.target.value})} className="w-full shrink-0 sm:w-auto sm:flex-1"/>
      <Input type="password" placeholder="新密码（至少 6 位）" autoComplete="new-password" value={pwForm.new_password} onChange={e=>setPwForm({...pwForm,new_password:e.target.value})} className="w-full shrink-0 sm:w-auto sm:flex-1"/>
      <Button onClick={changePassword} disabled={pwBusy||!pwForm.old_password||pwForm.new_password.length<6}>{pwBusy?"修改中…":"修改密码"}</Button>
      <Button variant="outline" onClick={logout}><LogOut className="size-4"/>退出登录</Button>
    </div>
  </section>
            </>)}
            {settingsTab==="domains"&&(<>
  <section>
    <h3 className="mb-2 flex items-center gap-2 text-sm font-semibold"><Globe className="size-4"/>添加域名</h3>
    <div className="flex gap-2">
      <Input className="min-w-0 flex-1" placeholder="example.com" value={newDomain} onChange={e=>setNewDomain(e.target.value)}/>
      <Button className="shrink-0" onClick={addDomain} disabled={!newDomain.trim()}><Plus className="size-4"/>添加</Button>
    </div>
    <p className="mt-1 text-xs text-muted-foreground">添加后自动生成 DKIM 密钥，并给出要去 DNS 服务商添加的解析记录。</p>
  </section>
  {domains.map(d=>(
    <section key={d.id} className="anim-fade rounded-lg border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-0 font-medium break-all">{d.name}</span>
        <Button size="sm" variant="outline" onClick={()=>verifyDomain(d.id)}>验证解析</Button>
        <Button size="sm" variant="ghost" className="ml-auto text-destructive" onClick={async()=>{try{await api.deleteDomain(d.id);await refreshMeta();}catch(e){setSettingsMsg(e instanceof Error?e.message:"删除失败");}}}><Trash2 className="size-4"/>删除域名</Button>
      </div>
      <div className="mt-3 space-y-2">
        {d.records.map((r,i)=>{
          const v=verifyResults[d.id]?.[i];
          const key=`${d.id}-${i}`;
          return (
          <div key={i} className="rounded-md bg-muted/60 px-3 py-2 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <Badge variant="outline">{r.type}</Badge>
              <span className="min-w-0 font-mono break-all">{r.host}</span>
              {r.priority!=null&&<span className="text-muted-foreground">优先级 {r.priority}</span>}
              {v&&<span className={v.ok?"text-green-600":"text-destructive"}>{v.ok?"已生效":v.note}</span>}
              <Button size="sm" variant="ghost" className="ml-auto" onClick={()=>copyText(r.value,key)}>
                {copied===key?<Check className="size-3.5"/>:<Copy className="size-3.5"/>}复制值</Button>
            </div>
            <p className="mt-1 font-mono break-all">{r.value}</p>
            <p className="mt-0.5 text-muted-foreground">{r.purpose}</p>
            {v&&!v.ok&&v.found.length>0&&<p className="mt-0.5 break-all text-muted-foreground">当前查到：{v.found.join("；")}</p>}
          </div>);})}
      </div>
    </section>))}
            </>)}
            {settingsTab==="accounts"&&(<>
  <section>
    <h3 className="mb-2 flex items-center gap-2 text-sm font-semibold"><Mail className="size-4"/>创建邮箱账号</h3>
    {domains.length===0?<p className="text-sm text-muted-foreground">先添加域名，才能创建域名邮箱。</p>:(
    <div className="flex flex-col gap-2 sm:flex-row">
      <div className="flex min-w-0 flex-1 items-center gap-1">
        <Input className="min-w-0 flex-1" placeholder="前缀，如 parker" value={newLocal} onChange={e=>setNewLocal(e.target.value)}/>
        <span className="text-sm text-muted-foreground">@</span>
        <select className={`${SELECT_CLS} min-w-0 max-w-[46%] shrink`} value={newAccountDomain||domains[0].id} onChange={e=>setNewAccountDomain(e.target.value)}>
          {domains.map(d=><option key={d.id} value={d.id}>{d.name}</option>)}
        </select>
      </div>
      <Input type="password" placeholder="密码（至少 6 位）" value={newPassword} onChange={e=>setNewPassword(e.target.value)} className="sm:w-44"/>
      <Button className="shrink-0" onClick={addAccount} disabled={!newLocal.trim()||newPassword.length<6}><Plus className="size-4"/>创建</Button>
    </div>)}
  </section>
  <section>
    <h3 className="mb-2 text-sm font-semibold">已有邮箱账号</h3>
    <div className="space-y-1">
      {accounts.filter(a=>a.kind!=="external").length===0&&<p className="text-sm text-muted-foreground">暂无邮箱账号。</p>}
      {accounts.filter(a=>a.kind!=="external").map(a=>(
        <div key={a.id} className="flex min-h-10 items-center gap-2 rounded-lg px-2 py-1 text-sm transition-colors hover:bg-muted">
          <span className="min-w-0 flex-1">
            <span className="block truncate">{a.address}
              {a.is_demo&&<span className="ml-2 text-xs text-muted-foreground">演示账号（种子数据）</span>}
              {a.kind==="external"&&<span className="ml-2 text-xs text-muted-foreground">{PROVIDER_NAME[a.provider]??"外部"}邮箱{a.auth_type==="oauth"?"（OAuth 登录）":""}</span>}
            </span>
            {a.kind==="external"&&a.last_sync_error&&<span className="block truncate text-xs text-destructive">上次同步失败：{a.last_sync_error}</span>}
            {a.kind==="external"&&!a.last_sync_error&&a.last_sync_at&&<span className="block text-xs text-muted-foreground">上次同步：{new Date(a.last_sync_at).toLocaleString("zh-CN")}</span>}
          </span>
          {a.kind==="external"&&(
            <Button size="sm" variant="outline" className="shrink-0" disabled={syncingId===a.id} onClick={()=>syncExternal(a.id)}>
              <RefreshCw className={cn("size-3.5",syncingId===a.id&&"animate-spin")}/>同步</Button>)}
          <Button size="sm" variant="ghost" className="shrink-0 text-destructive" onClick={async()=>{try{await api.deleteAccount(a.id);if(accountId===a.id)setAccountId("");await refreshMeta();}catch(e){setSettingsMsg(e instanceof Error?e.message:"删除失败");}}}>
            <X className="size-4"/>删除</Button>
        </div>))}
    </div>
  </section>
            </>)}
            {settingsTab==="external"&&(<>
  <section>
    <h3 className="mb-2 flex items-center gap-2 text-sm font-semibold"><Mail className="size-4"/>接入外部邮箱</h3>
    <div className="flex flex-col gap-2 sm:flex-row">
      <Button variant="outline" className="w-full shrink-0 sm:w-auto sm:flex-1" disabled={oauthBusy!==""} onClick={()=>oauthLogin("google")}>
        {oauthBusy==="google"?"跳转中…":"用 Google 登录（Gmail）"}</Button>
      <Button variant="outline" className="w-full shrink-0 sm:w-auto sm:flex-1" disabled={oauthBusy!==""} onClick={()=>oauthLogin("microsoft")}>
        {oauthBusy==="microsoft"?"跳转中…":"用 Microsoft 登录（Outlook）"}</Button>
    </div>
    {oauthStatus&&(!oauthStatus.google.configured||!oauthStatus.microsoft.configured)&&(
      <div className="mt-2 space-y-1 text-xs leading-5 text-muted-foreground [overflow-wrap:anywhere]">
        {!oauthStatus.google.configured&&<p>Google OAuth 未配置：{oauthStatus.google.hint}</p>}
        {!oauthStatus.microsoft.configured&&<p>Microsoft OAuth 未配置：{oauthStatus.microsoft.hint}</p>}
      </div>)}
    {oauthStatus&&oauthStatus.google.configured&&oauthStatus.microsoft.configured&&(
      <p className="mt-2 text-xs text-muted-foreground [overflow-wrap:anywhere]">Google / Microsoft OAuth 已配置，点上方按钮跳转授权，回来自动同步。回调地址：{oauthStatus.google.redirect_uri} / {oauthStatus.microsoft.redirect_uri}</p>)}
    <p className="mt-2 text-xs text-muted-foreground">QQ 邮箱和 163 邮箱没有公开的 OAuth 邮箱接入，请用下方授权码方式接入。</p>
    <div className="mt-3 flex flex-wrap gap-2">
      {["outlook","gmail","qq","163","custom"].map(key=>{const p=PROVIDERS[key];return (
        <Button key={key} size="sm" variant={extProvider===key?"default":"outline"} onClick={()=>pickProvider(key)}>{p.name}</Button>);})}
    </div>
    <p className="mt-2 text-xs leading-5 text-muted-foreground">{PROVIDERS[extProvider].hint}</p>
    <div className="mt-3 flex flex-col gap-2 sm:flex-row">
      <Input placeholder="邮箱地址" value={extForm.address} onChange={e=>setExtForm({...extForm,address:e.target.value})} className="w-full shrink-0 sm:w-auto sm:flex-1"/>
      <Input type="password" placeholder="授权码 / 应用专用密码" value={extForm.password} onChange={e=>setExtForm({...extForm,password:e.target.value})} className="w-full shrink-0 sm:w-auto sm:flex-1"/>
    </div>
    <div className="mt-2 grid grid-cols-2 gap-2 sm:grid-cols-4">
      <label className="block min-w-0 text-xs text-muted-foreground">IMAP 服务器<Input className="mt-1" value={extForm.imap_host} onChange={e=>setExtForm({...extForm,imap_host:e.target.value})}/></label>
      <label className="block min-w-0 text-xs text-muted-foreground">IMAP 端口<Input className="mt-1" inputMode="numeric" value={extForm.imap_port} onChange={e=>setExtForm({...extForm,imap_port:e.target.value})}/></label>
      <label className="block min-w-0 text-xs text-muted-foreground">SMTP 服务器<Input className="mt-1" value={extForm.smtp_host} onChange={e=>setExtForm({...extForm,smtp_host:e.target.value})}/></label>
      <label className="block min-w-0 text-xs text-muted-foreground">SMTP 端口<Input className="mt-1" inputMode="numeric" value={extForm.smtp_port} onChange={e=>setExtForm({...extForm,smtp_port:e.target.value})}/></label>
      <label className="block min-w-0 text-xs text-muted-foreground">IMAP 加密
        <select className={`${SELECT_CLS} mt-1 w-full`} value={extForm.imap_ssl?"ssl":"none"} onChange={e=>setExtForm({...extForm,imap_ssl:e.target.value==="ssl"})}>
          <option value="ssl">SSL</option><option value="none">无（明文）</option>
        </select></label>
      <label className="block min-w-0 text-xs text-muted-foreground">SMTP 加密
        <select className={`${SELECT_CLS} mt-1 w-full`} value={extForm.smtp_security} onChange={e=>setExtForm({...extForm,smtp_security:e.target.value})}>
          <option value="ssl">SSL</option><option value="starttls">STARTTLS</option><option value="none">无（明文）</option>
        </select></label>
      <div className="col-span-2 flex items-end">
        <Button className="w-full" onClick={addExternal} disabled={extBusy||!extForm.address.trim()||!extForm.password}>
          <RefreshCw className={cn("size-4",extBusy&&"animate-spin")}/>{extBusy?"接入中…":"接入并同步"}</Button>
      </div>
    </div>
    <p className="mt-2 text-xs text-muted-foreground">接入后自动同步收件箱最近 50 封；授权码加密存储在本机数据库，不会回显。删除外部账号会连同其同步的邮件一起删除。</p>
  </section>
  <section>
    <h3 className="mb-2 text-sm font-semibold">已接入的外部邮箱</h3>
    <div className="space-y-1">
      {accounts.filter(a=>a.kind==="external").length===0&&<p className="text-sm text-muted-foreground">暂未接入外部邮箱。</p>}
      {accounts.filter(a=>a.kind==="external").map(a=>(
        <div key={a.id} className="flex min-h-10 items-center gap-2 rounded-lg px-2 py-1 text-sm transition-colors hover:bg-muted">
          <span className="min-w-0 flex-1">
            <span className="block truncate">{a.address}
              {a.is_demo&&<span className="ml-2 text-xs text-muted-foreground">演示账号（种子数据）</span>}
              {a.kind==="external"&&<span className="ml-2 text-xs text-muted-foreground">{PROVIDER_NAME[a.provider]??"外部"}邮箱{a.auth_type==="oauth"?"（OAuth 登录）":""}</span>}
            </span>
            {a.kind==="external"&&a.last_sync_error&&<span className="block truncate text-xs text-destructive">上次同步失败：{a.last_sync_error}</span>}
            {a.kind==="external"&&!a.last_sync_error&&a.last_sync_at&&<span className="block text-xs text-muted-foreground">上次同步：{new Date(a.last_sync_at).toLocaleString("zh-CN")}</span>}
          </span>
          {a.kind==="external"&&(
            <Button size="sm" variant="outline" className="shrink-0" disabled={syncingId===a.id} onClick={()=>syncExternal(a.id)}>
              <RefreshCw className={cn("size-3.5",syncingId===a.id&&"animate-spin")}/>同步</Button>)}
          <Button size="sm" variant="ghost" className="shrink-0 text-destructive" onClick={async()=>{try{await api.deleteAccount(a.id);if(accountId===a.id)setAccountId("");await refreshMeta();}catch(e){setSettingsMsg(e instanceof Error?e.message:"删除失败");}}}>
            <X className="size-4"/>删除</Button>
        </div>))}
    </div>
  </section>
            </>)}
          </div>
        </main>
      </div>
    </div>);
  }
  return(
  <div className="anim-fade flex h-dvh w-full overflow-hidden bg-background text-foreground">
    <aside className={cn("hidden shrink-0 flex-col border-r transition-all md:flex",collapsed?"w-16":"w-60")}>
      {navContent(false)}
    </aside>
    {drawerOpen&&(
      <div className="fixed inset-0 z-50 md:hidden">
        <div className="anim-overlay absolute inset-0 bg-black/40" onClick={()=>setDrawerOpen(false)}/>
        <aside className="anim-drawer absolute inset-y-0 left-0 flex w-72 max-w-[85vw] flex-col bg-background shadow-xl">
          {navContent(true)}
        </aside>
      </div>)}

    <section className="flex w-full min-w-0 flex-1 flex-col md:w-96 md:flex-none md:shrink-0 md:border-r">
      <div className="flex items-center gap-2 border-b px-3 py-2 md:hidden">
        <Button variant="ghost" size="icon" aria-label="打开导航" onClick={()=>setDrawerOpen(true)}><Menu className="size-5"/></Button>
        <span className="min-w-0 flex-1 truncate font-semibold">{view.name}</span>
        <Button className="shrink-0" onClick={()=>setComposeOpen(true)}><PenLine className="size-4"/>写邮件</Button>
      </div>
      <div className="flex items-center gap-2 border-b p-3">
        <div className="relative min-w-0 flex-1">
          <Search className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"/>
          <Input className="pl-8" placeholder="搜索发件人、主题、内容…" value={query} onChange={e=>setQuery(e.target.value)}/>
        </div>
        <DropdownMenu>
          <DropdownMenuTrigger render={<Button variant="outline" className="shrink-0"><SlidersHorizontal className="size-3.5"/> 筛选</Button>}/>
          <DropdownMenuContent>
            <DropdownMenuItem onClick={()=>setTab("unread")}>只看未读</DropdownMenuItem>
            <DropdownMenuItem onClick={()=>setTab("all")}>显示全部</DropdownMenuItem>
            <DropdownMenuItem onClick={()=>setQuery("")}>清空搜索</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      <div className="flex items-center gap-1 border-b px-3 py-2">
        <h1 className="hidden text-base font-semibold md:block">{view.name}</h1>
        <Button variant="ghost" size="icon-sm" aria-label="刷新" onClick={()=>{load();refreshMeta();}}><RefreshCw className={cn("size-4",loading&&"animate-spin")}/></Button>
        <Button variant="ghost" size="icon-sm" aria-label="更多"><MoreHorizontal className="size-4"/></Button>
        <Tabs value={tab} onValueChange={v=>setTab(String(v))} className="ml-auto">
          <TabsList><TabsTrigger value="all">全部</TabsTrigger><TabsTrigger value="unread">未读</TabsTrigger></TabsList>
        </Tabs>
      </div>
      {error&&<p key={error} className="anim-toast border-b bg-destructive/10 px-3 py-2 text-sm break-words text-destructive">{error}</p>}
      <ScrollArea className="min-h-0 flex-1"><div key={`${view.type}-${view.key}-${tab}-${accountId}`}>
        {emails.length===0?<p className="anim-fade py-16 text-center text-sm text-muted-foreground">这里暂时空着</p>
        :emails.map((e,i)=>(
          <button key={e.id} style={{"--i":i} as React.CSSProperties} onClick={()=>openEmail(e)} className={cn("anim-item block w-full border-b px-4 py-3 text-left transition-colors hover:bg-muted/60",selected?.id===e.id&&"bg-muted")}>
            <div className="flex items-baseline gap-2">
              {!e.is_read&&<span className="size-2 shrink-0 rounded-full bg-blue-500"/>}
              <span className={cn("min-w-0 flex-1 truncate text-sm",!e.is_read&&"font-semibold")}>{e.folder==="sent"||e.folder==="drafts"?e.to_addr:e.from_name}</span>
              {e.is_starred&&<Star className="size-3.5 fill-amber-400 text-amber-400"/>}
              <span className="text-xs text-muted-foreground">{fmtDate(e.created_at)}</span>
            </div>
            <p className={cn("mt-0.5 truncate text-sm",!e.is_read&&"font-medium")}>{e.subject||"（无主题）"}</p>
            <p className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">{e.snippet}</p>
            {e.labels.length>0&&<div className="mt-1.5 flex gap-1">{e.labels.map(k=>labelMap[k]&&(
              <Badge key={k} variant="outline" className="gap-1"><span className="size-1.5 rounded-full" style={{background:labelMap[k].color}}/>{labelMap[k].name}</Badge>))}</div>}
          </button>))}</div>
      </ScrollArea>
    </section>

    <main className={cn("min-w-0 flex-1 flex-col bg-background",selected?"fixed inset-0 z-40 flex md:static md:z-auto":"hidden md:flex")}>
      {!selected?(
        <div className="anim-fade flex flex-1 flex-col items-center justify-center gap-3 text-muted-foreground">
          <Mail className="size-12 stroke-1"/><p className="text-sm">选择一封邮件以查看详情</p>
        </div>):(<>
        <div className="flex shrink-0 items-center gap-1 overflow-x-auto border-b px-2 py-2 [&>button]:shrink-0 md:px-4">
          <Button variant="ghost" size="sm" className="md:hidden" onClick={()=>setSelected(null)}><ArrowLeft className="size-4"/>返回</Button>
          <Button variant="ghost" size="sm" onClick={()=>act(async()=>{setSelected(await api.patch(selected.id,{is_starred:!selected.is_starred}));})}>
            <Star className={cn("size-4",selected.is_starred&&"fill-amber-400 text-amber-400")}/>{selected.is_starred?"取消星标":"星标"}</Button>
          <Button variant="ghost" size="sm" onClick={()=>act(async()=>{await api.patch(selected.id,{is_read:!selected.is_read});setSelected(null);})}>
            <MailOpen className="size-4"/>{selected.is_read?"标为未读":"标为已读"}</Button>
          {selected.folder!=="archive"
            ?<Button variant="ghost" size="sm" onClick={()=>act(async()=>{await api.patch(selected.id,{folder:"archive"});setSelected(null);})}><Archive className="size-4"/>归档</Button>
            :<Button variant="ghost" size="sm" onClick={()=>act(async()=>{await api.patch(selected.id,{folder:"inbox"});setSelected(null);})}><ArchiveRestore className="size-4"/>移回收件箱</Button>}
          <Button variant="ghost" size="sm" className="text-destructive" onClick={()=>act(async()=>{await api.remove(selected.id);setSelected(null);})}>
            <Trash2 className="size-4"/>{selected.folder==="trash"?"彻底删除":"删除"}</Button>
        </div>
        <ScrollArea className="min-h-0 flex-1"><div key={selected.id} className="anim-detail mx-auto max-w-3xl px-4 py-5 md:px-6 md:py-6">
          <h2 className="text-xl font-semibold break-words">{selected.subject||"（无主题）"}</h2>
          <div className="mt-4 flex items-center gap-3">
            <Avatar><AvatarFallback>{selected.from_name.slice(0,1)}</AvatarFallback></Avatar>
            <div className="min-w-0 flex-1">
              <p className="truncate text-sm font-medium">{selected.from_name} <span className="font-normal text-muted-foreground">&lt;{selected.from_addr}&gt;</span></p>
              <p className="truncate text-xs text-muted-foreground">收件人：{selected.to_addr}</p>
            </div>
            <span className="shrink-0 text-xs text-muted-foreground">{new Date(selected.created_at).toLocaleString("zh-CN")}</span>
          </div>
          <Separator className="my-5"/>
          {selected.delivery_status==="failed"&&<p className="anim-toast mb-4 rounded-md bg-destructive/10 px-3 py-2 text-sm text-destructive">发送失败：{selected.delivery_error}</p>}
          <div className="text-sm leading-7 whitespace-pre-wrap [overflow-wrap:anywhere]">{selected.body}</div>
          {selected.attachments.length>0&&<div className="mt-5 space-y-1">{selected.attachments.map((a,i)=>(
            <p key={i} className="flex items-center gap-2 text-sm text-muted-foreground"><Paperclip className="size-4"/>{a.filename}<span className="text-xs">({Math.max(1,Math.round(a.size/1024))} KB)</span></p>))}</div>}
        </div></ScrollArea></>)}
    </main>

    <Dialog open={composeOpen} onOpenChange={setComposeOpen}>
      <DialogContent className="max-h-[92dvh] overflow-x-hidden overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>写邮件</DialogTitle></DialogHeader>
        <div className="space-y-3">
          <label className="block text-xs text-muted-foreground">发件人
            <select className={`${SELECT_CLS} mt-1 w-full`} value={accountId} onChange={e=>setAccountId(e.target.value)}>
              {accounts.map(a=><option key={a.id} value={a.id}>{a.address}{a.is_demo?"（演示）":""}</option>)}
            </select></label>
          <Input placeholder="收件人" value={form.to_addr} onChange={e=>setForm({...form,to_addr:e.target.value})}/>
          <Input placeholder="主题" value={form.subject} onChange={e=>setForm({...form,subject:e.target.value})}/>
          <Textarea placeholder="正文…" rows={10} value={form.body} onChange={e=>setForm({...form,body:e.target.value})}/>
        </div>
        <DialogFooter>
          <Button variant="outline" disabled={!form.to_addr.trim()&&!form.subject.trim()&&!form.body.trim()} onClick={()=>submitCompose(true)}>存草稿</Button>
          <Button disabled={!form.to_addr.trim()} onClick={()=>submitCompose(false)}><Send className="size-4"/>发送</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>);
}
