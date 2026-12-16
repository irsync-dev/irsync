# Setting up the Apple Developer account

This guide sets up everything irsync's release builds need to sign and
notarize the macOS binaries, as planned in
[ADR-0048](adr/ADR-0048-sign-and-notarize-macos-builds.md). At the end you
have:

- a **Developer ID Application certificate**, which signs `irsync` and
  `fileset`;
- an **App Store Connect API key**, which sends them to Apple's notary
  service;
- six **GitHub secrets** in the `macos-signing` environment, which the
  release build reads.

You need a Mac with Xcode or the Command Line Tools
(`xcode-select --install`), an Apple Account with two-factor
authentication, and admin rights on `irsync-dev/irsync`. Set aside an
afternoon for steps 2 to 7. Enrollment (step 1) can take from a few
minutes to a few weeks.

## 1. Enroll in the Apple Developer Program

The program costs USD 99 a year (or the local price). Without it you
can't make a Developer ID certificate.

First decide **whose name users will see**. The certificate's name is
shown by Gatekeeper and in System Settings, and it can't be changed
later without a new account.

- **Individual:** the name is your legal name, such as
  `Developer ID Application: Jane Doe (A1B2C3D4E5)`. Enrollment usually
  takes minutes.
- **Organization:** the name is the organization's legal name. You need
  a legal entity, a D-U-N-S number for it (free from Dun & Bradstreet,
  and it can take a week or two), and a website on the organization's
  domain. Apple may call to check that you can sign for the organization.

To enroll:

1. Go to [developer.apple.com/programs/enroll](https://developer.apple.com/programs/enroll/)
   and sign in with your Apple Account. The Apple Developer app on an
   iPhone or Mac is often faster, because it checks your ID on the device.
2. Choose the entity type, fill in the details, and pay.
3. Wait for the "Welcome to the Apple Developer Program" email.

Then open [developer.apple.com/account](https://developer.apple.com/account).
Under **Membership details** you'll find the **Team ID**, a 10-character
code such as `A1B2C3D4E5`. Note it down. It ends the certificate's name,
and the release build checks that the binaries carry it.

## 2. Make a certificate signing request

A Developer ID certificate can only be made by the **Account Holder**
(the person who enrolled). Do steps 2 to 4 on that person's Mac.

The request holds a new private key, which stays in your login keychain.

1. Open **Keychain Access** (in `/System/Library/CoreServices/Applications`
   on recent macOS, or search Spotlight).
2. Choose **Keychain Access > Certificate Assistant > Request a
   Certificate From a Certificate Authority…**
3. Enter your email address and a common name, such as
   `irsync Developer ID`. Leave the CA email empty.
4. Choose **Saved to disk** and continue. This writes
   `CertificateSigningRequest.certSigningRequest`.

## 3. Create the Developer ID Application certificate

1. Go to [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources/certificates/list)
   and click **+**.
2. Under **Software**, choose **Developer ID Application**. Don't choose
   "Developer ID Installer" (that one is for `.pkg` files, which irsync
   doesn't ship) or "Apple Distribution" (that one is for the App Store).
3. Leave the profile type at **G2 Sub-CA** and upload the request from
   step 2.
4. Download `developerID_application.cer` and double-click it. Keychain
   Access adds it to the login keychain, next to its private key.

Check that macOS sees a usable signing identity:

```sh
security find-identity -v -p codesigning
```

You should see a line like this one:

```text
1) 3F2A…9C "Developer ID Application: Jane Doe (A1B2C3D4E5)"
```

The quoted text is the **signing identity**. You'll use it in step 5 and
for the `CODESIGN_IDENTITY` secret.

Xcode can do steps 2 and 3 for you (**Settings > Accounts > Manage
Certificates > + > Developer ID Application**), and the result is the
same.

The certificate lasts five years. An Apple Developer team can have only
a few Developer ID certificates at once, so don't make spares.

## 4. Export the certificate and key as a .p12 file

The release build runs on a fresh GitHub runner, so it needs the
certificate and its private key in one file.

1. In Keychain Access, select the **login** keychain and the **My
   Certificates** tab. The certificate has a disclosure triangle with the
   private key under it. If there's no triangle, the key is on another
   Mac and the export won't work.
2. Right-click the certificate (not the key) and choose **Export…**
3. Pick the **Personal Information Exchange (.p12)** format and save it
   as `DeveloperID.p12`.
4. Set a long, random password. You'll store it as
   `CODESIGN_CERTIFICATE_PASSWORD`. A password manager can generate one.

Check what's inside:

```sh
openssl pkcs12 -in DeveloperID.p12 -nokeys -info -legacy \
  | openssl x509 -noout -subject -enddate
```

This shows the certificate's subject (with your name and Team ID) and its
expiry date. Drop `-legacy` if your OpenSSL rejects it. The LibreSSL that
comes with macOS doesn't need it.

Keep a copy of the `.p12` and its password in your password manager.
It's the only backup of the private key.

## 5. Sign and notarize once by hand

Do this before you set up the release build. A new team's first
submissions are sometimes held for hours for review, or fail with error
7000 because the team isn't set up for notarization yet. It's better to
find out now than during a release.

This step needs the API key from step 6, so you can do step 6 first.

Use any `irsync` binary for macOS, for example from the latest
prerelease.

```sh
# Sign with the hardened runtime and a secure timestamp.
codesign --force --options runtime --timestamp \
  --sign "Developer ID Application: Jane Doe (A1B2C3D4E5)" ./irsync
codesign --verify --strict --verbose=2 ./irsync

# The notary service takes a zip, not a bare binary.
ditto -c -k ./irsync irsync.zip

# Submit and wait for the result.
xcrun notarytool submit irsync.zip \
  --key ~/AuthKey_ABC123DEFG.p8 \
  --key-id ABC123DEFG \
  --issuer 69a6de7e-0000-0000-0000-000000000000 \
  --wait
```

The last command should end with `status: Accepted`. If it says
`Invalid`, ask for the log with the submission ID it printed:

```sh
xcrun notarytool log SUBMISSION-ID \
  --key ~/AuthKey_ABC123DEFG.p8 --key-id ABC123DEFG \
  --issuer 69a6de7e-0000-0000-0000-000000000000
```

A bare binary can't be stapled, so there's no `xcrun stapler` step. The
first time the binary runs, Gatekeeper checks its notarization online.

If the submission is still "In Progress" after a day, contact
[Apple Developer Support](https://developer.apple.com/contact/) and give
them the submission ID.

## 6. Create an App Store Connect API key

The release build signs in to the notary service with an API key, not
your Apple Account password. A key can be revoked on its own without
touching your account.

1. Sign in to [App Store Connect](https://appstoreconnect.apple.com) and
   open **Users and Access > Integrations > App Store Connect API**.
2. The first time, the Account Holder must click **Request Access** and
   accept the terms.
3. Under **Team Keys**, click **+** (Generate API Key).
4. Name it `irsync release notarization` and give it the **Developer**
   role. That's enough for notarization, and it can't publish apps or
   change users.
5. Click **Generate**, then **Download API Key**. You get
   `AuthKey_ABC123DEFG.p8`. **You can download it only once.** Store it
   in your password manager straight away.
6. Note the **Key ID** (shown in the key's row, and part of the file
   name) and the **Issuer ID** (a UUID shown above the list of keys).

Check the key:

```sh
xcrun notarytool history \
  --key ~/AuthKey_ABC123DEFG.p8 --key-id ABC123DEFG \
  --issuer 69a6de7e-0000-0000-0000-000000000000
```

An empty list (or a list of your submissions) means the key works. An
authentication error means one of the three values is wrong.

## 7. Add the secrets to GitHub

The secrets live in the `macos-signing` environment. Only workflow runs
on `release-*` branches can read them, and those branches are protected.
They don't go in the `release` environment, which is for publishing and
opens only for `v*` tags.

`tools/github_settings.py` creates the environment once the signing work
from ADR-0048 is merged. Until then, create it by hand:

1. Open the repository's **Settings > Environments > New environment**
   and name it `macos-signing`.
2. Under **Deployment branches and tags**, choose **Selected branches and
   tags** and add the branch rule `release-*`.
3. Leave **Required reviewers** off. Nightly prerelease runs of release
   branches must not wait for an approval.

Then set the six secrets from your Mac. `gh` reads each value from
standard input, so none of them ends up in your shell history.

```sh
repo=irsync-dev/irsync
env=macos-signing

base64 -i DeveloperID.p12 | gh secret set CODESIGN_CERTIFICATE --repo $repo --env $env
gh secret set CODESIGN_CERTIFICATE_PASSWORD --repo $repo --env $env
gh secret set CODESIGN_IDENTITY --repo $repo --env $env \
  --body "Developer ID Application: Jane Doe (A1B2C3D4E5)"

gh secret set NOTARY_KEY --repo $repo --env $env < ~/AuthKey_ABC123DEFG.p8
gh secret set NOTARY_KEY_ID --repo $repo --env $env --body ABC123DEFG
gh secret set NOTARY_ISSUER --repo $repo --env $env \
  --body 69a6de7e-0000-0000-0000-000000000000
```

`gh secret set` without `--body` asks for the value, so type or paste the
`.p12` password when it prompts.

| Secret | What it holds |
| --- | --- |
| `CODESIGN_CERTIFICATE` | The `.p12` file from step 4, base64-encoded |
| `CODESIGN_CERTIFICATE_PASSWORD` | The `.p12` password |
| `CODESIGN_IDENTITY` | The signing identity, `Developer ID Application: NAME (TEAMID)` |
| `NOTARY_KEY` | The contents of the `.p8` file, as it is or base64-encoded (both work) |
| `NOTARY_KEY_ID` | The API key's Key ID |
| `NOTARY_ISSUER` | The Issuer ID |

Check that all six are there:

```sh
gh secret list --repo irsync-dev/irsync --env macos-signing
```

When you're done, delete the loose copies of `DeveloperID.p12` and
`AuthKey_*.p8` from your Mac. Keep only the copies in your password
manager.

## Renewing

- **The certificate** expires after five years. A few weeks before, make
  a new one (steps 2 to 4) and update `CODESIGN_CERTIFICATE` and
  `CODESIGN_CERTIFICATE_PASSWORD`. `CODESIGN_IDENTITY` stays the same as
  long as the name and Team ID do. Binaries signed with the old
  certificate keep working after it expires, because they carry a secure
  timestamp.
- **The API key** doesn't expire. Replace it if it may have leaked, or
  when the person who made it leaves.
- **The membership** renews every year. If it lapses, notarization stops
  working, but binaries that were already notarized keep working.

## If something leaks

- **The API key:** revoke it in App Store Connect (**Users and Access >
  Integrations**), make a new one, and update the three `NOTARY_*`
  secrets. Nothing that was already shipped is affected.
- **The `.p12` file and its password:** contact
  [Apple Developer Support](https://developer.apple.com/contact/) before
  you revoke the certificate yourself. Revoking a Developer ID
  certificate can stop every binary signed with it from launching on
  users' Macs, so Apple helps choose a revocation date that blocks only
  what was signed after the leak. Then make a new certificate and update
  the secrets.
