# Privacy policy

This policy covers the Localwi app for Windows and macOS, published by
[Butialabs](https://butialabs.com). Last updated: December 31, 2026.

Localwi has no accounts, telemetry, analytics, ads or crash reporting. Your settings, projects,
databases and logs stay on your computer, and Butialabs has no server that receives them. The app
does contact other companies' servers for updates, downloads and a few features you start yourself.

## Data kept on your computer

On Windows, Localwi keeps its data in the folder where it is installed. On macOS it uses
`~/Library/Application Support/Localwi`. You can choose other folders for projects and databases.

The data includes:

- your preferences and projects: names, folders, addresses, environment variables, processes and
  scheduled tasks (`usr/localwi.ini`, `usr/sites.json`)
- database passwords that Localwi generated, stored as plain text (`usr/db-passwords.txt`)
- the local certificate authority, project certificates and their private keys (`usr/ssl`)
- logs from services, processes, scheduled tasks and sharing, and of the requests made to your
  projects, which can hold visitors' IP addresses, paths and browser names
- your databases, the emails Mailpit catches and the files stored in RustFS
- audit results, cached public data, update history and the copies made before an update
  (`usr/modules`)

Localwi also adds your project addresses to the system's hosts file. If you ask it to, it adds its
certificate authority to your trusted certificates, its commands to your PATH and an entry to start
at sign-in. Your project files stay in the folders you picked.

## Connections Localwi makes

Every server Localwi contacts sees your IP address, as with any internet request. Localwi's own
requests identify themselves only as "Localwi" and carry no user or device identifier.

| When | Server | What is sent |
| --- | --- | --- |
| At start and every 6 hours, to look for a new version. You can turn this off in Preferences > Updates | GitHub | Nothing about you or your projects |
| Weekly, or on "Check for new versions", to update the list of service versions. The weekly update can't be turned off | GitHub (`raw.githubusercontent.com`) | Nothing about you or your projects |
| When you open the release notes, or install or update Localwi, a service, an extension or a tool | GitHub, or the download site of that project, such as nginx.org, php.net, MySQL, MariaDB, EnterpriseDB, MongoDB or static-php.dev; Nix on macOS | The file requested |
| When you run a WordPress audit or update | wordpress.org, wpvulnerability.net, endoflife.date, GitHub | Names of the site's plugins and themes, and the WordPress version. The audit can also trigger WordPress's own update check, which may send the site's address and other details |
| When you run a Security Audit or update packages | OSV.dev, Packagist, npm | Names and versions of the packages in your lock files, which can include private package names |
| When you clone, fetch, pull or push | The Git server of that repository | What Git sends, using your own Git credentials |

The programs you run through Localwi, such as your projects, their dependencies, PHP, Composer, npm
and Docker, can make connections of their own. This policy doesn't cover those.

## Sharing a project publicly

No project is shared until you start sharing it. Localwi then runs Cloudflare's `cloudflared`, which
gives the project a public `trycloudflare.com` address. Anyone with that address can open the project
and see whatever it shows, so don't share projects that hold real personal data.

While a project is shared, its requests and responses pass through Cloudflare. Cloudflare processes
them, including visitors' IP addresses, under the
[Cloudflare privacy policy](https://www.cloudflare.com/privacypolicy/). Visits are also recorded in
the project's logs on your computer.

Sharing ends when you stop it or close Localwi.

## AI tools (MCP)

In versions with MCP support, an AI assistant that you set up on your computer can read project
details, logs and recent requests. If you allow more access, it can also control services and read
database passwords. Localwi gives this data only to that assistant, which may send it to its provider
under the provider's own policy. You can turn this off in Preferences > AI (MCP).

## Who receives data

Butialabs doesn't collect, sell or share your data. The services named above receive what this page
describes directly from your computer, and they handle and keep it under their own policies.
Anything you write in a GitHub issue is public.

## Retention and deletion

Localwi keeps its data until you delete it, with these exceptions:

- When Nginx starts, each project's web server log is cut to its latest 8 MB.
- The sharing log is replaced each time you share that project.
- Module updates keep a limited number of copies and history entries, and remove the oldest.

Uninstalling removes the program but keeps your data. To delete everything:

1. Move out any project or database you want to keep, then uninstall Localwi. If you use the
   portable version, quit it.
2. Delete Localwi's folder, and any other folder you chose for databases.
3. Remove Localwi's lines from the hosts file. If you added them, also remove its certificate
   authority from your trusted certificates, its `bin\shims` folder from your PATH and its sign-in
   entry.

Butialabs has no copy of your data to delete. For data held by a service named above, contact that
service.

## Changes and contact

Changes to this policy are published on this page, and you can see every version in its
[history](https://github.com/butialabs/localwi/commits/main/PRIVACY.md). If you have a question,
[open an issue](https://github.com/butialabs/localwi/issues), and leave personal data out of it
because issues are public.
