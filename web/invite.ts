// A fragment never travels in the HTTP request, access logs or Referer.
const invite = location.hash.slice(1);
window.addEventListener("hashchange", () => location.reload());
const message = document.querySelector("#message")!;
const enter = document.querySelector<HTMLButtonElement>("button.enter")!;
const invalid = "This invitation is missing, expired or revoked. Ask for a new link.";
if (/^[0-9a-f]{64}$/.test(invite)) enter.disabled = false;
else message.textContent = invalid;

enter.onclick = async () => {
  enter.disabled = true;
  message.textContent = "Checking invitation…";
  try {
    const response = await fetch("/session", {
      method: "POST", headers: {"Content-Type":"application/json"},
      body: JSON.stringify({invite}), redirect: "error",
    });
    if (response.status === 403) {
      message.textContent = invalid;
      return;
    }
    if (!response.ok) throw new Error();
    location.reload();
  } catch {
    message.textContent = "Couldn’t reach the room. Try again.";
    enter.disabled = false;
  }
};
