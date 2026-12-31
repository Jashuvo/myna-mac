# Signing Myna

macOS files the permissions you give an app under its **id** (`app.myna.personal`) and its **signature**. Myna asks for up to three: to record the screen, to hear another app, and to move its window aside. Change either and macOS treats the new build as a stranger.

There are three ways to sign.

## 1. Ad hoc: nothing to set up

`scripts/build-app.sh` does this by itself. It is fine for a first try. The signature changes with every build, so macOS asks for the permissions again after each one.

## 2. Your own certificate: permissions that last

This is free and needs no Apple account. You make the certificate once and keep it.

1. Open **Keychain Access** and choose **Keychain Access > Certificate Assistant > Create a Certificate**.
2. Give it a name such as `Myna Local`, set **Identity Type** to **Self-Signed Root** and **Certificate Type** to **Code Signing**, and press **Create**.
3. Build with it:

```sh
SIGN_IDENTITY="Myna Local" scripts/build-app.sh
```

macOS may ask whether `codesign` may use the key. **Always Allow** saves you the question next time.

Use the same certificate for every later build. If it is lost or replaced, the app still runs, but each permission has to be given once more. To move it to another Mac, export it from Keychain Access as a `.p12` file with a password, and keep that file out of this folder.

## 3. A Developer ID: an app for other people

An app signed the first two ways makes macOS warn whoever downloads it, and they have to allow it in **System Settings > Privacy & Security > Open Anyway**. To avoid that, you need a paid Apple Developer account, a Developer ID certificate and Apple's notarization, which also asks for the hardened runtime (`codesign --options runtime`). This project isn't set up for that yet.

The **silent microphone** is a small sound driver of its own, signed with the same certificate as the app. macOS may refuse a driver that isn't signed with a Developer ID. Reports differ, and nobody has checked it with Myna yet. If yours refuses it, [BlackHole](https://github.com/ExistentialAudio/BlackHole) does the same job and is signed by its maker.

## A fork needs its own id

Two apps with the same id get in each other's way. Set one of your own while building:

```sh
BUNDLE_ID=com.example.myna SIGN_IDENTITY="Myna Local" scripts/build-app.sh
```

## Never commit a key

Whoever has the private key can sign an app that macOS takes for yours. `.gitignore` keeps the usual key files out, but check `git status` all the same.
