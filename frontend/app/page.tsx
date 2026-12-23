"use client";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTheme } from "next-themes";
import { Archive, ArchiveRestore, ChevronDown, ChevronLeft, ArrowLeft, Clock, Copy, File, Inbox, Mail, MailOpen, Menu, Moon, MoreHorizontal, PenLine, RefreshCw, Search, Send, Settings, SlidersHorizontal, Star, Sun, Trash2 } from "lucide-react";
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
import { api, type Email, type FolderInfo, type LabelInfo } from "@/lib/api";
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
  const [error,setError]=useState("");
  const [loading,setLoading]=useState(false);
  const refreshMeta=useCallback(async()=>{try{const[f,l]=await Promise.all([api.folders(),api.labels()]);setFolders(f);setLabels(l);setError("");}catch{setError("连不上后端，请先启动 Rust 服务（见 README）");}},[]);
  const load=useCallback(async()=>{setLoading(true);try{setEmails(await api.emails({folder:view.type==="folder"&&view.key!=="starred"?view.key:undefined,starred:view.key==="starred",label:view.type==="label"?view.key:undefined,unread:tab==="unread",q:query||undefined}));setError("");}catch{setError("连不上后端，请先启动 Rust 服务（见 README）");}setLoading(false);},[view,tab,query]);
  useEffect(()=>{refreshMeta();},[refreshMeta]);
  useEffect(()=>{const t=setTimeout(load,query?300:0);return()=>clearTimeout(t);},[load,query]);
  const labelMap=useMemo(()=>Object.fromEntries(labels.map(l=>[l.key,l])),[labels]);
  async function act(fn:()=>Promise<unknown>){await fn();await Promise.all([load(),refreshMeta()]);}
  async function openEmail(e:Email){setSelected(e);if(!e.is_read){const u=await api.patch(e.id,{is_read:true}).catch(()=>e);setSelected(u);setEmails(xs=>xs.map(x=>x.id===e.id?u:x));refreshMeta();}}
  async function submitCompose(draft:boolean){await api.compose({...form,draft});setComposeOpen(false);setForm({to_addr:"",subject:"",body:""});await Promise.all([load(),refreshMeta()]);}

  const navContent=(mobile:boolean)=>{
    const isCollapsed=mobile?false:collapsed;
    const navigate=(v:{type:"folder"|"label";key:string;name:string})=>{setView(v);setSelected(null);setDrawerOpen(false);};
    return (<>

      <div className="flex items-center gap-2 px-3 pt-3">
        <div className="flex size-7 items-center justify-center rounded-full bg-foreground text-background"><Mail className="size-4"/></div>
        {!isCollapsed&&<span className="font-semibold">冰美式</span>}
        <div className="ml-auto flex">
          <Button variant="ghost" size="icon-sm" aria-label="切换主题" onClick={()=>setTheme(resolvedTheme==="dark"?"light":"dark")}>{resolvedTheme==="dark"?<Sun className="size-4"/>:<Moon className="size-4"/>}</Button>
          <Button variant="ghost" size="icon-sm" aria-label="设置"><Settings className="size-4"/></Button>
        </div>
      </div>
      {!isCollapsed&&(
        <div className="flex items-center gap-1 px-3 pt-3">
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="outline" size="sm" className="flex-1 justify-start"><Mail className="size-3.5"/> vip18@seemail.example<ChevronDown className="ml-auto size-3.5"/></Button>}/>
            <DropdownMenuContent>
              <DropdownMenuItem>vip18@seemail.example</DropdownMenuItem>
              <DropdownMenuItem disabled>添加账号（本地演示版暂不支持）</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <Button variant="outline" size="icon-sm" aria-label="复制邮箱地址" onClick={()=>navigator.clipboard?.writeText("vip18@seemail.example")}><Copy className="size-3.5"/></Button>
        </div>)}
      <div className="px-3 pt-3"><Button className="w-full" onClick={()=>{setDrawerOpen(false);setComposeOpen(true);}}><PenLine className="size-4"/>{!isCollapsed&&"写邮件"}</Button></div>
      <ScrollArea className="flex-1 px-2 py-3">
        {!isCollapsed&&<p className="px-2 pb-1 text-xs text-muted-foreground">邮件</p>}
        {folders.map(f=>(
          <button key={f.key} onClick={()=>navigate({type:"folder",key:f.key,name:f.name})}
            className={cn("flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-muted",view.type==="folder"&&view.key===f.key&&"bg-muted font-medium")}>
            {ICONS[f.key]}{!isCollapsed&&<span className="flex-1 text-left">{f.name}</span>}
            {!isCollapsed&&f.unread>0&&<Badge variant="secondary">{f.unread}</Badge>}
            {!isCollapsed&&f.unread===0&&f.count>0&&<span className="text-xs text-muted-foreground">{f.count}</span>}
          </button>))}
        {!isCollapsed&&(<>
          <button className="mt-4 flex w-full items-center px-2 pb-1 text-xs text-muted-foreground" onClick={()=>setFoldersOpen(!foldersOpen)}>
            <ChevronDown className={cn("size-3 transition-transform",!foldersOpen&&"-rotate-90")}/>文件夹<span className="ml-auto text-sm">+</span></button>
          {foldersOpen&&<p className="px-2 py-1 text-sm text-muted-foreground">暂无自定义文件夹</p>}
          <button className="mt-4 flex w-full items-center px-2 pb-1 text-xs text-muted-foreground" onClick={()=>setLabelsOpen(!labelsOpen)}>
            <ChevronDown className={cn("size-3 transition-transform",!labelsOpen&&"-rotate-90")}/>标签<span className="ml-auto text-sm">+</span></button>
          {labelsOpen&&labels.map(l=>(
            <button key={l.key} onClick={()=>navigate({type:"label",key:l.key,name:l.name})}
              className={cn("flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-muted",view.type==="label"&&view.key===l.key&&"bg-muted font-medium")}>
              <span className="size-2 rounded-full" style={{background:l.color}}/><span className="flex-1 text-left">{l.name}</span>
              {l.count>0&&<span className="text-xs text-muted-foreground">{l.count}</span>}
            </button>))}
        </>)}
      </ScrollArea>
      <button className={cn("items-center gap-1 border-t px-3 py-2.5 text-sm text-muted-foreground hover:bg-muted",mobile?"hidden":"flex")} onClick={()=>setCollapsed(!collapsed)}>
        <ChevronLeft className={cn("size-4 transition-transform",isCollapsed&&"rotate-180")}/>{!isCollapsed&&"收起导航栏"}
      </button>
    </>);};

  return(
  <div className="flex h-dvh w-full overflow-hidden bg-background text-foreground">
    <aside className={cn("hidden shrink-0 flex-col border-r transition-all md:flex",collapsed?"w-16":"w-60")}>
      {navContent(false)}
    </aside>
    {drawerOpen&&(
      <div className="fixed inset-0 z-50 md:hidden">
        <div className="absolute inset-0 bg-black/40" onClick={()=>setDrawerOpen(false)}/>
        <aside className="absolute inset-y-0 left-0 flex w-72 max-w-[85vw] flex-col bg-background shadow-xl">
          {navContent(true)}
        </aside>
      </div>)}

    <section className="flex w-full min-w-0 flex-1 flex-col md:w-96 md:flex-none md:shrink-0 md:border-r">
      <div className="flex items-center gap-2 border-b px-3 py-2 md:hidden">
        <Button variant="ghost" size="icon-sm" aria-label="打开导航" onClick={()=>setDrawerOpen(true)}><Menu className="size-5"/></Button>
        <span className="flex-1 truncate font-semibold">{view.name}</span>
        <Button size="sm" onClick={()=>setComposeOpen(true)}><PenLine className="size-4"/>写邮件</Button>
      </div>
      <div className="flex items-center gap-2 border-b p-3">
        <div className="relative flex-1">
          <Search className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"/>
          <Input className="pl-8" placeholder="搜索发件人、主题、内容…" value={query} onChange={e=>setQuery(e.target.value)}/>
        </div>
        <DropdownMenu>
          <DropdownMenuTrigger render={<Button variant="outline" size="sm"><SlidersHorizontal className="size-3.5"/> 筛选</Button>}/>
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
      {error&&<p className="border-b bg-destructive/10 px-3 py-2 text-sm text-destructive">{error}</p>}
      <ScrollArea className="flex-1">
        {emails.length===0?<p className="py-16 text-center text-sm text-muted-foreground">这里暂时空着</p>
        :emails.map(e=>(
          <button key={e.id} onClick={()=>openEmail(e)} className={cn("block w-full border-b px-4 py-3 text-left hover:bg-muted/60",selected?.id===e.id&&"bg-muted")}>
            <div className="flex items-baseline gap-2">
              {!e.is_read&&<span className="size-2 shrink-0 rounded-full bg-blue-500"/>}
              <span className={cn("flex-1 truncate text-sm",!e.is_read&&"font-semibold")}>{e.folder==="sent"||e.folder==="drafts"?e.to_addr:e.from_name}</span>
              {e.is_starred&&<Star className="size-3.5 fill-amber-400 text-amber-400"/>}
              <span className="text-xs text-muted-foreground">{fmtDate(e.created_at)}</span>
            </div>
            <p className={cn("mt-0.5 truncate text-sm",!e.is_read&&"font-medium")}>{e.subject||"（无主题）"}</p>
            <p className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">{e.snippet}</p>
            {e.labels.length>0&&<div className="mt-1.5 flex gap-1">{e.labels.map(k=>labelMap[k]&&(
              <Badge key={k} variant="outline" className="gap-1"><span className="size-1.5 rounded-full" style={{background:labelMap[k].color}}/>{labelMap[k].name}</Badge>))}</div>}
          </button>))}
      </ScrollArea>
    </section>

    <main className={cn("min-w-0 flex-1 flex-col bg-background",selected?"fixed inset-0 z-40 flex md:static md:z-auto":"hidden md:flex")}>
      {!selected?(
        <div className="flex flex-1 flex-col items-center justify-center gap-3 text-muted-foreground">
          <Mail className="size-12 stroke-1"/><p className="text-sm">选择一封邮件以查看详情</p>
        </div>):(<>
        <div className="flex flex-wrap items-center gap-1 border-b px-2 py-2 md:px-4">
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
        <ScrollArea className="flex-1"><div className="mx-auto max-w-3xl px-4 py-5 md:px-6 md:py-6">
          <h2 className="text-xl font-semibold">{selected.subject||"（无主题）"}</h2>
          <div className="mt-4 flex items-center gap-3">
            <Avatar><AvatarFallback>{selected.from_name.slice(0,1)}</AvatarFallback></Avatar>
            <div className="min-w-0 flex-1">
              <p className="truncate text-sm font-medium">{selected.from_name} <span className="font-normal text-muted-foreground">&lt;{selected.from_addr}&gt;</span></p>
              <p className="truncate text-xs text-muted-foreground">收件人：{selected.to_addr}</p>
            </div>
            <span className="text-xs text-muted-foreground">{new Date(selected.created_at).toLocaleString("zh-CN")}</span>
          </div>
          <Separator className="my-5"/>
          <div className="text-sm leading-7 whitespace-pre-wrap">{selected.body}</div>
        </div></ScrollArea></>)}
    </main>

    <Dialog open={composeOpen} onOpenChange={setComposeOpen}>
      <DialogContent className="max-h-[92dvh] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>写邮件</DialogTitle></DialogHeader>
        <div className="space-y-3">
          <Input placeholder="收件人" value={form.to_addr} onChange={e=>setForm({...form,to_addr:e.target.value})}/>
          <Input placeholder="主题" value={form.subject} onChange={e=>setForm({...form,subject:e.target.value})}/>
          <Textarea placeholder="正文…" rows={10} value={form.body} onChange={e=>setForm({...form,body:e.target.value})}/>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={()=>submitCompose(true)}>存草稿</Button>
          <Button onClick={()=>submitCompose(false)}><Send className="size-4"/>发送</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>);
}
