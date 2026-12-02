# Queenbee

A queen who manages its bees => sessions.

Queenbee orchestre les sessions RDP locales dans lesquelles tournent les macros
Bee Swarm Simulator (Natro Macro, Revolution Macro). Elle ne remplace pas les
macros : elle gère les sessions et sert de point de contrôle unique.

## État

Phase 1 :
- configuration TOML (`%APPDATA%\Queenbee\queenbee.toml`) ;
- mots de passe Windows dans le Gestionnaire d'identifiants (`TERMSRV/<adresse>`) ;
- ouverture d'une session avec mstsc (une adresse de bouclage par abeille) ;
- détection de RDPWrapKit et installation guidée (téléchargement GitHub vérifié
  par SHA-256, élévation uniquement pour l'installeur) ;
- interface au style Windows 10, thème clair/sombre et couleur d'accent du système.

## Compiler et lancer

```powershell
cargo run            # version de développement (avec console)
cargo build --release
cargo test           # tests rapides
cargo test -- --ignored   # + Gestionnaire d'identifiants et téléchargement réel
```

`QUEENBEE_CONFIG=C:\chemin\test.toml` permet d'utiliser une autre configuration.

## Sécurité

- Aucun mot de passe en clair : Gestionnaire d'identifiants Windows uniquement.
- Aucun cookie Roblox (`.ROBLOSECURITY`), jamais.
- Le dépôt refuse les cookies : `.gitignore` + hook pre-commit. À activer une
  fois après chaque clone :

  ```powershell
  git config core.hooksPath .githooks
  ```
