/** Exclude expiring CDN signatures and counters from a message comparison. */
export function discordMessageSnapshot(message: any) {
  return { id: message.id, channelId: message.channel_id, authorId: message.author?.id, webhookId: message.webhook_id,
    content: message.content || '', pinned:Boolean(message.pinned), flags: Number(message.flags || 0) & (4 | 32768),
    embeds: (message.embeds || []).map((embed: any) => ({ title: embed.title, description: embed.description, url: embed.url, color: embed.color, fields: embed.fields, author: embed.author && {name:embed.author.name,url:embed.author.url}, footer: embed.footer && {text:embed.footer.text}, image: embed.image && {url:embed.image.url?.split('?')[0]}, thumbnail: embed.thumbnail && {url:embed.thumbnail.url?.split('?')[0]} })),
    components: (message.components || []).map((row:any)=>({type:row.type,components:(row.components || []).map((button:any)=>({type:button.type,style:button.style,label:button.label,url:button.url,disabled:Boolean(button.disabled),...(button.emoji?{emoji:{id:button.emoji.id,name:button.emoji.name,animated:Boolean(button.emoji.animated)}}:{})}))})),
    attachments: (message.attachments || []).map((file: any) => ({ id: file.id, filename: file.filename, description: file.description || '', size: file.size, is_spoiler: Boolean(file.is_spoiler || file.filename?.startsWith('SPOILER_')) })) };
}

export const discordThreadSnapshot = (thread: any) => ({id:thread.id,name:thread.name,applied_tags:thread.applied_tags || [],archived:Boolean(thread.thread_metadata?.archived),locked:Boolean(thread.thread_metadata?.locked),auto_archive_duration:thread.thread_metadata?.auto_archive_duration});
