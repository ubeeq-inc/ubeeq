type DiscordEditImage = {
  assetId: string;
  workId: string;
  mime: string;
  checksum: string;
  image?: { checksumSha256?: string };
};

type ImagePublication<File> = {
  batches: readonly {
    files: File[];
    text: string;
    remoteSnapshot?: { attachments?: readonly { id?: string }[] };
  }[];
  link?: string;
  secondaryLinks?: readonly { label: string; url: string }[];
};

type ReviewedAsset = { assetId: string; replacedByAssetId?: string };
export function retainDiscordPublishedImages<File extends DiscordEditImage>(
  publication: ImagePublication<File>, previousPublication: ImagePublication<File>,
  listAssets: (workId: string) => readonly ReviewedAsset[],
) {
        const previous=previousPublication.batches.flatMap(batch=>batch.files);
        for(const [index,batch] of publication.batches.entries())batch.files=batch.files.map(file=>{
          if(!file.mime.startsWith('image/'))return file;
          const sameSource=(old:File)=>{if(old.workId!==file.workId)return false;let assetId=old.assetId;const seen=new Set<string>(),assets=listAssets(file.workId);while(!seen.has(assetId)){if(assetId===file.assetId)return true;seen.add(assetId);const next=assets.find(asset=>asset.assetId===assetId)?.replacedByAssetId;if(!next)return false;assetId=next;}return false;};
          const matches=previous.filter(sameSource);
          const local=previousPublication.batches[index]?.files.find(sameSource);
          if(!local&&new Set(matches.map(old=>old.image?.checksumSha256??old.checksum)).size>1)throw Error('This image has several published versions. Review image replacement or edit individual messages.');
          return local??matches[0]??file;
        });
}

export function buildDiscordEditMessageDrafts(
  publication: ImagePublication<DiscordEditImage>, previousPublication: ImagePublication<DiscordEditImage>,
  messages: readonly any[], replaceImages: boolean,
) {
      return publication.batches.map((batch,index)=>({content:batch.text,embeds:[],components:index===0?[{type:1,components:[...(publication!.link?[{type:2,style:5,label:'View full content',url:publication!.link}]:[]),...(publication!.secondaryLinks || []).map(link=>({type:2,style:5,...link}))]}].filter(row=>row.components.length):[],attachments:batch.files.map(file=>{
        const oldIndex = previousPublication.batches[index]?.files.findIndex(old=>old.assetId===file.assetId&&(old.image?.checksumSha256??old.checksum)===(file.image?.checksumSha256??file.checksum)) ?? -1;
        const old = oldIndex>=0 ? previousPublication.batches[index].remoteSnapshot?.attachments?.[oldIndex] : undefined;
        const retained = old && messages[index]?.attachments?.find((item:any)=>item.id===old.id);
        if(replaceImages&&file.mime.startsWith('image/')){
          const previousIndex=previousPublication.batches[index]?.files.findIndex(old=>old.assetId===file.assetId)??-1;
          const previousId=previousPublication.batches[index]?.remoteSnapshot?.attachments?.[previousIndex]?.id;
          const previous=messages[index]?.attachments?.find((attachment:any)=>attachment.id===previousId);
          return {assetId:file.assetId,description:previous?.description||'',is_spoiler:Boolean(previous?.is_spoiler||previous?.filename?.startsWith('SPOILER_'))};
        }
        if(!retained&&file.mime.startsWith('image/')&&previousPublication.batches.some(batch=>batch.files.some(old=>old.assetId===file.assetId)))throw Error('An existing image could not be retained in its message. Review image replacement or edit individual messages.');
        return retained ? {id:retained.id,description:retained.description || '',is_spoiler:Boolean(retained.is_spoiler||retained.filename?.startsWith('SPOILER_'))} : {assetId:file.assetId};
      })}));
}
