const files = document.createElement("input");
files.type = "file";
files.multiple = true;
files.accept = "video/*,audio/*,image/jpeg,image/png,image/webp,.mkv,.m4a,.flac,.opus";
document.querySelector<HTMLButtonElement>("#upload")!.onclick = () => files.click();
files.onchange = () => {
  enqueue(Array.from(files.files!));
  files.value = "";
};

const overlay = document.createElement("div");
overlay.id = "drop-media";
overlay.popover = "manual";
overlay.textContent = "Drop images, audio or video to add to the playlist";
document.body.append(overlay);

let depth = 0;
function clearDrag() {
  depth = 0;
  if (overlay.matches(":popover-open")) overlay.hidePopover();
}
window.addEventListener("dragend", clearDrag);
window.addEventListener("blur", clearDrag);
window.addEventListener("dragenter", event => {
  if (event.dataTransfer?.types.includes("Files") && ++depth === 1) overlay.showPopover();
});
window.addEventListener("dragleave", () => {
  if (depth && --depth === 0) clearDrag();
});
window.addEventListener("dragover", event => {
  if (!event.dataTransfer?.types.includes("Files")) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = "copy";
});
window.addEventListener("drop", event => {
  clearDrag();
  if (!event.dataTransfer?.types.includes("Files")) return;
  event.preventDefault();
  enqueue(Array.from(event.dataTransfer.files));
});

const panel = document.createElement("div");
panel.id = "uploads";
panel.popover = "manual";
const label = document.createElement("div");
label.role = "status";
const progress = document.createElement("progress");
progress.ariaLabel = "Upload progress";
const errors = document.createElement("small");
errors.role = "alert";
const dismiss = document.createElement("button");
dismiss.textContent = "Dismiss";
dismiss.onclick = () => {
  errors.replaceChildren();
  dismiss.hidden = true;
  if (!queue.length) panel.hidePopover();
};
const cancel = document.createElement("button");
cancel.textContent = "Cancel";
panel.append(label, progress, cancel, errors, dismiss);
document.body.append(panel);

type Upload = { file: File; id: string; offset: number };
const chunkSize = 4 * 1024 * 1024;
const queue: Upload[] = [];
function enqueue(batch: File[]) {
  if (!batch.length) return;
  const idle = !queue.length;
  for (const file of batch) {
    if (!file.size) report(file, "This file is empty.");
    else if (/^(?:(audio|video)\/|image\/(jpeg|png|webp)$)/.test(file.type) ||
        /\.(jpe?g|png|webp|mp4|m4v|mov|mkv|webm|avi|mp3|m4a|flac|ogg|oga|opus|wav|aac|aiff?)$/i.test(file.name))
      queue.push({file, id:crypto.randomUUID(), offset:0});
    else report(file, "Choose a JPEG, PNG, WebP, audio or video file.");
  }
  if (!panel.matches(":popover-open")) panel.showPopover();
  if (idle) next();
  else describe();
}

function describe() {
  const waiting = queue.length - 1;
  const stage = progress.value === 1 ? "Checking" : "Uploading";
  label.textContent = stage + (waiting ? ` · ${waiting} waiting` : "") + " — " + queue[0].file.name;
}

function report(file: File, reason: string, upload?: Upload) {
  const issue = document.createElement("div");
  issue.textContent = file.name + ": " + reason;
  if (upload) {
    const retry = document.createElement("button");
    retry.textContent = upload.offset ? "Resume" : "Retry";
    if (upload.offset) issue.append(` ${Math.floor(100 * upload.offset / file.size)}% saved.`);
    retry.onclick = () => {
      issue.remove();
      dismiss.hidden = !errors.childElementCount;
      queue.push(upload);
      if (queue.length === 1) next();
      else describe();
    };
    issue.append(retry);
  }
  errors.append(issue);
  dismiss.hidden = false;
}

function next() {
  label.hidden = progress.hidden = cancel.hidden = !queue.length;
  dismiss.hidden = !errors.childElementCount;
  if (!queue.length) {
    cancel.onclick = null;
    if (dismiss.hidden) panel.hidePopover();
    return;
  }
  const upload = queue[0];
  const {file, offset, id} = upload;
  const end = Math.min(offset + chunkSize, file.size);
  progress.value = offset / file.size;
  cancel.disabled = false;
  describe();
  const xhr = new XMLHttpRequest();
  xhr.open("POST", "/upload");
  xhr.setRequestHeader("X-Upload-Name", encodeURIComponent(file.name));
  xhr.setRequestHeader("X-Upload-Id", id);
  xhr.setRequestHeader("X-Upload-Offset", String(offset));
  xhr.setRequestHeader("X-Upload-Size", String(file.size));
  let cancelled = false;
  cancel.onclick = () => {
    cancelled = true;
    xhr.abort();
  };
  xhr.upload.onprogress = event => {
    progress.value = (offset + event.loaded) / file.size;
    if (progress.value === 1) {
      cancel.disabled = true;
      describe();
    }
  };
  xhr.onloadend = () => {
    if (xhr.status === 204 && end < file.size) {
      upload.offset = end;
    } else {
      queue.shift();
      if (xhr.status !== 201) {
        const reason: Record<number,string> = {
          0: cancelled ? "Cancelled." : "Upload interrupted.",
          401: "Reopen your invitation to upload.",
          410: "Upload expired. Retry from the start.",
          413: "File exceeds the upload limit.",
          415: "Unreadable or unsupported media.",
          429: "Server busy. Try again shortly.",
          507: "Not enough server storage.",
        };
        if (xhr.status === 410) upload.offset = 0;
        const retryable = ![400,401,403,413,415].includes(xhr.status);
        report(file, reason[xhr.status] ?? "Upload failed.", retryable ? upload : undefined);
      }
    }
    next();
  };
  xhr.send(file.slice(offset, end));
}
