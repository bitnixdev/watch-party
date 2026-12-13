const files = document.createElement("input");
files.type = "file";
files.multiple = true;
files.accept = "video/*,audio/*,.mkv,.m4a,.flac,.opus";
document.querySelector<HTMLButtonElement>("#upload")!.onclick = () => files.click();
files.onchange = () => {
  enqueue(Array.from(files.files!));
  files.value = "";
};

const overlay = document.createElement("div");
overlay.id = "drop-media";
overlay.popover = "manual";
overlay.textContent = "Drop audio or video to add to the playlist";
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
panel.append(label, progress, errors, dismiss);
document.body.append(panel);

const queue: File[] = [];
function enqueue(batch: File[]) {
  if (!batch.length) return;
  const idle = !queue.length;
  for (const file of batch) {
    if (/^(audio|video)\//.test(file.type) ||
        /\.(mp4|m4v|mov|mkv|webm|avi|mp3|m4a|flac|ogg|oga|opus|wav|aac|aiff?)$/i.test(file.name)) queue.push(file);
    else report(file, "Choose an audio or video file.");
  }
  if (!panel.matches(":popover-open")) panel.showPopover();
  if (idle) next();
  else describe();
}

function describe() {
  const waiting = queue.length - 1;
  const stage = progress.value === 1 ? "Checking" : "Uploading";
  label.textContent = stage + (waiting ? ` · ${waiting} waiting` : "") + " — " + queue[0].name;
}

function report(file: File, reason: string) {
  const issue = document.createElement("div");
  issue.textContent = file.name + ": " + reason;
  errors.append(issue);
  dismiss.hidden = false;
}

function next() {
  label.hidden = progress.hidden = !queue.length;
  dismiss.hidden = !errors.childElementCount;
  if (!queue.length) {
    if (dismiss.hidden) panel.hidePopover();
    return;
  }
  const file = queue[0];
  progress.value = 0;
  describe();
  const xhr = new XMLHttpRequest();
  xhr.open("POST", "/upload");
  xhr.setRequestHeader("X-Upload-Name", encodeURIComponent(file.name));
  xhr.upload.onprogress = event => {
    if (event.lengthComputable) progress.value = event.loaded / event.total;
    if (progress.value === 1) describe();
  };
  xhr.onloadend = () => {
    if (xhr.status !== 201) {
      const reason: Record<number,string> = {
        401: "Reopen your invitation to upload.",
        413: "File exceeds the upload limit.",
        415: "Unreadable or unsupported media.",
        429: "Server busy. Try again shortly.",
        507: "Not enough server storage.",
      };
      report(file, reason[xhr.status] ?? "Upload failed. Try again.");
    }
    queue.shift();
    next();
  };
  xhr.send(file);
}
