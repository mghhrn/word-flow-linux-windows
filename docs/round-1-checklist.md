# Word Flow, test round 1

Thank you for testing. It takes about 15 minutes. You need the file `word-flow_…_amd64.deb`, Ubuntu 26.04 and your
administrator password. Nothing you say is saved or sent. The app never goes online.

Tick a box if you see what is written beside it. If you see something else, write it down in a few words. If a step does
not apply, for example because you do not have the app, skip it.

## 1. Install (3 minutes)

1. Open a terminal in the folder with the file and run `sudo apt install ./word-flow_*_amd64.deb`
   - ☐ It ends without an error. A note about a file that `_apt` cannot read is harmless.
2. **Log out and in again.** Ubuntu finds the new desktop part only then.
3. Open **Word Flow** from your apps. Beside "Desktop extension", click **Turn On**.
   - ☐ "Keyboard service" and "Desktop extension" both say **on**.

## 2. The key (1 minute)

Hold **right Ctrl** for a second, then release. If your keyboard has no right Ctrl, choose another under "Hold key".

- ☐ While you hold it, a small dark capsule shows at the bottom of the screen, and its bars move when you speak.
- ☐ "Last hold" shows the time.
- ☐ Click **Press a Key** and press the key to the right of the space bar. Do it again for other keys near it that you
  rarely use. Each time a name or a number appears.

## 3. Insert text in your apps (5 minutes)

In each app, click where you would type. Then **hold and release the key twice**, with two seconds between. The first
time Word Flow inserts directly, the second time it pastes. You should see two sentences:

> Test 1 direct: hello, سلام دنیا. Test 2 paste: hello, سلام دنیا.

Do not press Enter. Delete the sentences when you like. In a terminal the second sentence may be highlighted: that is
normal.

| App | Both sentences appear, once each |
|---|---|
| Text Editor | ☐ |
| Terminal | ☐ |
| Firefox, address bar | ☐ |
| Firefox, Google Docs or a mail you are writing | ☐ |
| Chrome, any text field | ☐ |
| VS Code, in a file | ☐ |
| VS Code, in its terminal | ☐ |
| LibreOffice Writer | ☐ |
| Files, while renaming a file (press Escape afterwards) | ☐ |
| Slack, Discord or another chat | ☐ |

Now go back to Word Flow. Under **Results**, click **Correct** or **Wrong** for each line.

## 4. Secure places (1 minute)

Hold the key in each. Nothing may be inserted.

- ☐ The password field of a website in **Firefox**: "Can't dictate in a secure field"
- ☐ The password field of a website in **Chrome**: the same message
- ☐ The lock screen (Super+L): nothing happens

## 5. The clipboard (2 minutes)

Each time: copy, then hold the key **twice** in Text Editor, then paste with Ctrl+V where it says.

- ☐ Copy an **image** in Firefox (right click, Copy Image). Paste into LibreOffice Writer: the image appears.
- ☐ Copy a **file** in Files. Paste into another folder: the file appears.

## 6. Real speech and speed (2 minutes)

1. Under **What is inserted**, choose **What I say, in English**. In Text Editor, hold the key, say two English
   sentences, and release.
   - ☐ Your words appear, in less than a second.
   - ☐ If you speak Persian: choose **What I say, in Persian** and do the same. The capsule shows **FA** while you speak,
     and your words appear in Persian.
2. Play a video in full screen and hold the key for a second.
   - ☐ The capsule shows on top, and the video stays in full screen.
3. Plug in the charger. At the bottom of the Word Flow window, click **Measure** and wait until four times are shown.

## 7. Send the result (1 minute)

Click **Show Report…**, read it, click **Copy**, and send the text. It contains your computer's model, your keyboards and
microphones, the names of the apps you tested, and times. It does not contain what you said, your name, or the titles of
your windows. Please also send what you wrote down, and a photo of this list if you ticked it on paper.

If something was strange, for example the whole desktop felt slow, say so even if you are not sure.

## To remove it

    sudo apt purge word-flow

Then log out and in.
