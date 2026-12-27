# bead: bead.toml (PER-144), a project's committed defaults for the main CLI's settings:
# [install] cooldown, cooldown-exempt, features, test, mirror-only, distroprefs, disable,
# show-logs; [perl] download; [exec] keep-perl5lib. Any other key is an error naming the
# file and line; integrity, turning the audit off, force and hooks are refused
# ([[audit.ignore]] acknowledges one advisory: t/audit_ignore.t). The command line, then the
# environment (a BEAD_ variable for each key), win over it, each key on its own, and a
# higher layer's list replaces a lower one's (an empty one clears it). BEAD_TRACE says where
# each setting came from. Only the bead.toml next to the project's cpanfile counts, only for
# the main CLI. env.json records whether the feature selection was explicit or inherited
# (from BEAD_FEATURES or bead.toml).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use JSON::PP;
use Path::Tiny;

my $bead = Bead::Test::bead_bin();
my $traced = sub { my($text, $key) = @_; $text =~ /^\[trace [^\]]*\] setting \Q$key\E = (.*)$/m ? $1 : undef };
my $setting = sub { $traced->($_[0], "install.$_[1]") };

subtest 'features: bead.toml, explicit choices and what env.json records' => sub {
    my $app = cli();
    $app->write_cpanfile(<<'CF');
requires 'Try::Tiny';
feature 'tf', 'Test::Fatal' => sub {
    requires 'Test::Fatal';
};
CF
    my $has = sub {
        $app->cmd($bead, "exec", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
        $app->stdout;
    };
    my $env = sub { decode_json($app->dir->child('.bead/env.json')->slurp) };
    my $toml = sub { $app->write_file('bead.toml', "[install]\nfeatures = [$_[0]]\n") };

    $toml->('"tf"');
    {
        local $ENV{BEAD_TRACE} = 1;
        $app->cmd_ok($bead, "install");
    }
    like $setting->($app->stderr, 'features'), qr/^\[tf\] \(\S+bead\.toml:2\)$/, "traced: from bead.toml's line";
    is $has->(), "yes", "a plain bead install takes bead.toml's features";
    is_deeply [$env->()->{features}, $env->()->{features_from}], [["tf"], "bead.toml"], "env.json: inherited from bead.toml";

    $app->cmd_ok($bead, "install", "--no-features");
    is $has->(), "no", "--no-features clears them";
    is $env->()->{features_from}, "explicit";
    $app->cmd_ok($bead, "update");
    is $has->(), "no", "bead update keeps an explicit selection over bead.toml's";

    $toml->('');
    $app->cmd_ok($bead, "install", "--feature", "tf");
    is $has->(), "yes", "--feature replaces bead.toml's list";
    is $env->()->{features_from}, "explicit";
    $app->cmd_ok($bead, "update");
    is $has->(), "yes", "and stays";

    # inherited: follows bead.toml when it changes
    $toml->('"tf"');
    $app->cmd_ok($bead, "install");
    is $env->()->{features_from}, "bead.toml";
    $toml->('');
    $app->cmd($bead, "exec", "perl", "-e1");
    like $app->stderr, qr/bead\.toml's features have changed since the last `bead install`/, "exec warns";
    $app->cmd($bead, "run", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^bead run: bead\.toml's features changed since the last install; installing the project first, with cpanfile\.snapshot's versions \(features: none\)$/m, "run reinstalls";
    is $app->stdout, "no", "with bead.toml's features now";
    is_deeply $env->()->{features}, [];
    $toml->('"tf"');
    $app->cmd_ok($bead, "update");
    is $has->(), "yes", "bead update follows bead.toml for an inherited selection";

    $toml->('"nope"');
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/bead\.toml:2: the cpanfile has no feature 'nope' \(its features: tf\)/, "an unknown feature names the line";
};

subtest 'features: a name given twice' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nfeature 'tf', 'TF' => sub { requires 'Test::Fatal' };\n");
    $app->write_file('bead.toml', "[install]\nfeatures = [\"tf\", \"tf\"]\n");
    $app->cmd_ok($bead, "install");
    is_deeply decode_json($app->dir->child('.bead/env.json')->slurp)->{features}, ["tf"], "recorded once";
    $app->cmd($bead, "exec", "perl", "-e1");
    is $app->stderr, "", "exec finds the install up to date";
    $app->cmd($bead, "run", "perl", "-e1");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/installing the project first/, "run doesn't install again";
};

subtest 'unknown and refused keys' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my $fails = sub {
        my($toml, $re, $name) = @_;
        $app->write_file('bead.toml', $toml);
        $app->cmd($bead, "install");
        is $app->exit_code, 2, "$name: exit 2";
        like $app->stderr, $re, $name;
        ok !$app->dir->child('cpanfile.snapshot')->exists, "$name: nothing installed";
    };
    $fails->("[install]\ntest = true\njobs = 4\n", qr{^error: \S+/bead\.toml:3: unknown key `install\.jobs`; \[install\] takes cooldown, cooldown-exempt, features, test, mirror-only, distroprefs, disable, show-logs, configure-timeout, build-timeout, test-timeout, retries$}m, "an unknown key");
    $fails->("[install]\nno-integrity = true\n", qr{\S+/bead\.toml:2: bead\.toml can't turn off integrity checks}, "no-integrity");
    $fails->("[install]\ntest = true\nforce = true\n", qr{\S+/bead\.toml:3: bead\.toml can't make failed tests install}, "force");
    $fails->("[audit]\ndisable = true\n", qr{\S+/bead\.toml:2: bead\.toml can't turn off the audit}, "audit suppression");
    $fails->("[audit]\nignore = [\"CVE-2020-1\"]\n", qr{\S+/bead\.toml:2: audit\.ignore must be a list of \[\[audit\.ignore\]\] tables}, "audit.ignore needs entries with a reason");
    $fails->("[hooks]\npre-install = \"make\"\n", qr{\S+/bead\.toml:1: bead\.toml runs no hooks or commands}, "hooks");
    $fails->("[perl]\ndownload = true\nversion = \"5.40\"\n", qr{^error: \S+/bead\.toml:3: unknown key `perl\.version`: \.perl-version pins the perl.*; \[perl\] takes download$}m, "an unknown key in [perl]");
    $fails->("[exec]\nkeep-perl5lib = \"yes\"\n", qr{\S+/bead\.toml:2: exec\.keep-perl5lib must be true or false, not a string}, "a bad value in [exec]");
    $fails->("[install]\ntest = \"yes\"\n", qr{\S+/bead\.toml:2: install\.test must be true or false, not a string}, "a bad value");
    $fails->("[install\n", qr{\S+/bead\.toml:1: }, "a TOML error");

    $app->cmd($bead, "exec", "perl", "-e1");
    like $app->stderr, qr{bead\.toml:1: }, "every project command of the main CLI reads it";

    # the front ends ignore it: a bad bead.toml changes nothing for them
    $app->write_file('bead.toml', "[install]\njobs = 4\nfeatures = [\"nope\"]\n");
    $app->cmd_ok($bead, "carton", "install");
    $app->cmd_ok($bead, "carmel", "install");
    $app->cmd_ok($bead, "cpm", "install");
    $app->cmd_ok($bead, "cpanm", "-L", "cpanm-local", "--installdeps", ".");
    unlike $app->stderr, qr/bead\.toml/, "cpanm too";
};

subtest 'tests: bead.toml, --test, --no-test' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    local $ENV{BEAD_TRACE} = 1;
    $app->cmd_ok($bead, "install");
    is $setting->($app->stderr, 'test'), "false (default)";
    $app->write_file('bead.toml', "[install]\ntest = true\n");
    $app->cmd_ok($bead, "install");
    like $setting->($app->stderr, 'test'), qr/^true \(\S+bead\.toml:2\)$/, "bead.toml turns tests on";
    $app->cmd_ok($bead, "install", "--no-test");
    is $setting->($app->stderr, 'test'), "false (--no-test)", "--no-test wins";
    $app->cmd_ok($bead, "install", "-f");
    like $setting->($app->stderr, 'test'), qr/^true /, "-f takes tests from bead.toml";
    $app->cmd($bead, "install", "-f", "--no-test");
    is $app->exit_code, 2, "-f with tests off";
    like $app->stderr, qr/-f\/--force installs a distribution whose tests fail, and tests are off/;
    $app->cmd_ok($bead, "add", "Test::Fatal");
    like $setting->($app->stderr, 'test'), qr/^true \(\S+bead\.toml:2\)$/, "bead add installs with it too";
    # every command that installs takes --no-test, as an option, not a module name
    $app->cmd_ok($bead, "add", "--no-test", "Test::Needs");
    is $setting->($app->stderr, 'test'), "false (--no-test)", "bead add --no-test";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Test::Needs';$/m, "--no-test isn't the test phase";
    $app->cmd_ok($bead, "update", "--no-test");
    is $setting->($app->stderr, 'test'), "false (--no-test)", "bead update --no-test";
    unlike $app->stdout . $app->stderr, qr/--no-test.*(isn't|not) (in|on)/, "not read as a module";
    $app->cmd_ok($bead, "update", "--no-test", "Try::Tiny");
    is $setting->($app->stderr, 'test'), "false (--no-test)", "bead update --no-test MODULE";
    $app->cmd_ok($bead, "remove", "--no-test", "Test::Needs");
    is $setting->($app->stderr, 'test'), "false (--no-test)", "bead remove --no-test";
    # audit --fix installs upgrades: it exits 1 when advisories stay open, so only its
    # setting is checked
    $app->cmd($bead, "audit", "--fix", "--no-test");
    is $setting->($app->stderr, 'test'), "false (--no-test)", "bead audit --fix --no-test";
    $app->cmd($bead, "audit", "--fix");
    like $setting->($app->stderr, 'test'), qr/^true \(\S+bead\.toml:2\)$/, "bead audit --fix takes bead.toml's";
    $app->cmd($bead, "audit", "--no-test");
    is $app->exit_code, 2, "--no-test is for --fix";
    $app->write_file('bead.toml', "[install]\ntest = false\n");
    $app->cmd_ok($bead, "update", "--test", "Try::Tiny");
    is $setting->($app->stderr, 'test'), "true (--test)", "bead update --test";
    $app->cmd($bead, "audit", "--fix", "--test");
    is $setting->($app->stderr, 'test'), "true (--test)", "bead audit --fix --test";
    # bead run installs first when the project changed: the cpanfile here
    $app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Test::Fatal';\nrequires 'Test::Needs';\n");
    $app->cmd_ok($bead, "run", "--test", "-e", "print qq{ran\\n}");
    is $setting->($app->stderr, 'test'), "true (--test)", "bead run --test, for its install";
    is $app->stdout, "ran\n";
};

subtest 'BEAD_TEST and BEAD_FEATURES: between the command line and bead.toml' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nfeature 'tf', 'TF' => sub { requires 'Test::Fatal' };\n");
    $app->write_file('bead.toml', "[install]\ntest = true\nfeatures = []\n");
    my $env = sub { decode_json($app->dir->child('.bead/env.json')->slurp) };
    local $ENV{BEAD_TRACE} = 1;
    {
        local $ENV{BEAD_TEST} = 0;
        local $ENV{BEAD_FEATURES} = "tf";
        $app->cmd_ok($bead, "install");
        is $setting->($app->stderr, 'test'), "false (BEAD_TEST)", "BEAD_TEST wins over bead.toml";
        is $setting->($app->stderr, 'features'), "[tf] (BEAD_FEATURES)", "BEAD_FEATURES too";
        is_deeply [$env->()->{features}, $env->()->{features_from}], [["tf"], "BEAD_FEATURES"], "env.json: inherited from BEAD_FEATURES";
        $app->cmd_ok($bead, "install", "--test", "--no-features");
        is $setting->($app->stderr, 'test'), "true (--test)", "--test wins over BEAD_TEST";
        is $setting->($app->stderr, 'features'), "[] (--no-features)", "--no-features over BEAD_FEATURES";
        $app->cmd_ok($bead, "install");
    }
    $app->cmd($bead, "exec", "perl", "-e1");
    like $app->stderr, qr/bead\.toml's features have changed since the last `bead install`/, "an inherited selection follows BEAD_FEATURES going away";
    {
        local $ENV{BEAD_FEATURES} = "";
        $app->write_file('bead.toml', "[install]\nfeatures = [\"tf\"]\n");
        $app->cmd_ok($bead, "install");
        is $setting->($app->stderr, 'features'), "[] (BEAD_FEATURES)", "set empty, it clears bead.toml's";
        local $ENV{BEAD_FEATURES} = "nope";
        $app->cmd($bead, "install");
        like $app->stderr, qr/BEAD_FEATURES: the cpanfile has no feature 'nope' \(its features: tf\)/, "an unknown feature names the variable";
    }
    {
        # the front ends don't read them
        local $ENV{BEAD_FEATURES} = "nope";
        local $ENV{BEAD_TEST} = 1;
        $app->cmd_ok($bead, "carmel", "install");
        is $setting->($app->stderr, 'test'), "false (default)", "bead carmel install ignores BEAD_TEST";
    }
};

subtest 'the other settings: bead.toml, the environment, the command line' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    $app->write_file('bead.toml', <<'TOML');
[install]
mirror-only = true
disable = ["make-j"]
show-logs = true

[perl]
download = false

[exec]
keep-perl5lib = true
TOML
    local $ENV{BEAD_TRACE} = 1;
    $app->cmd_ok($bead, "install");
    my $err = $app->stderr;
    like $setting->($err, 'mirror-only'), qr/^true \(\S+bead\.toml:2\)$/, "mirror-only";
    like $setting->($err, 'disable'), qr/^\[make-j\] \(\S+bead\.toml:3\)$/, "disable";
    like $setting->($err, 'show-logs'), qr/^true \(\S+bead\.toml:4\)$/, "show-logs";
    like $traced->($err, 'perl.download'), qr/^false \(\S+bead\.toml:7\)$/, "perl.download";
    {
        local $ENV{BEAD_MIRROR_ONLY} = 0;
        local $ENV{BEAD_DISABLE} = "";
        local $ENV{BEAD_SHOW_LOGS} = 0;
        $app->cmd_ok($bead, "install");
        $err = $app->stderr;
        is $setting->($err, 'mirror-only'), "false (BEAD_MIRROR_ONLY)", "BEAD_MIRROR_ONLY=0 wins over bead.toml";
        is $setting->($err, 'disable'), "[] (BEAD_DISABLE)", "BEAD_DISABLE set empty clears its list";
        is $setting->($err, 'show-logs'), "false (BEAD_SHOW_LOGS)", "BEAD_SHOW_LOGS wins over bead.toml";
        $app->cmd_ok($bead, "install", "--show-logs");
        is $setting->($app->stderr, 'show-logs'), "true (--show-logs)", "--show-logs wins over BEAD_SHOW_LOGS";
    }

    # exec.keep-perl5lib: the shell's PERL5LIB stays, unless BEAD_KEEP_PERL5LIB=0
    my $lib = Path::Tiny->tempdir;
    $lib->child("Undeclared.pm")->spew("package Undeclared; 1;\n");
    my $probe = 'print eval { require Undeclared; 1 } ? "kept" : "dropped"';
    local $ENV{PERL5LIB} = "$lib";
    $app->cmd_ok($bead, "exec", "perl", "-e", $probe);
    is $app->stdout, "kept", "bead.toml keeps the shell's PERL5LIB";
    like $traced->($app->stderr, 'exec.keep-perl5lib'), qr/^true \(\S+bead\.toml:10\)$/;
    {
        local $ENV{BEAD_KEEP_PERL5LIB} = 0;
        $app->cmd_ok($bead, "exec", "perl", "-e", $probe);
        is $app->stdout, "dropped", "BEAD_KEEP_PERL5LIB=0 wins over it";
        is $traced->($app->stderr, 'exec.keep-perl5lib'), "false (BEAD_KEEP_PERL5LIB)";
    }

    # perl.download = false: a missing pinned perl is an error, not a download
    $app->write_file('.perl-version', "5.6.2\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/perl 5\.6\.2 isn't installed and \S+bead\.toml:7 sets perl\.download = false/, "and says where it's off";
    unlike $app->stderr, qr/installing it/, "without trying a download";
    $app->dir->child('.perl-version')->remove;

    # the front ends: none of it
    $app->cmd_ok($bead, "carton", "install");
    is $traced->($app->stderr, 'install.mirror-only'), undef, "bead carton install doesn't trace bead.toml's settings";
    is $traced->($app->stderr, 'install.disable'), undef;
};

subtest 'the cooldown and its exemptions' => sub {
    # Try-Tiny 0.32 was released on 2024-08-16, 0.31 on 2021-11-23: the clock stands three
    # days after 0.32's release, so a 7d cooldown takes 0.31
    local $ENV{BEAD_COOLDOWN_NOW} = 1723847106 + 3 * 86400;
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my $pick = sub {
        $app->dir->child('cpanfile.snapshot')->remove;
        local $ENV{BEAD_TRACE} = 1;
        $app->cmd_ok(@_);
        $app->dir->child('cpanfile.snapshot')->slurp =~ /^  Try-Tiny-(\S+)$/m ? $1 : '';
    };
    $app->write_file('bead.toml', "[install]\ncooldown = \"7d\"\n");
    is $pick->($bead, "install"), "0.31", "bead.toml's cooldown";
    like $setting->($app->stderr, 'cooldown'), qr/^7d \(\S+bead\.toml:2\); install\.cooldown-exempt = \[\] \(default\)$/, "traced";

    is $pick->($bead, "install", "--cooldown-exempt", "Try::Tiny"), "0.32", "bead.toml's cooldown, the command line's exemption";
    like $setting->($app->stderr, 'cooldown'), qr/^7d \(\S+bead\.toml:2\); install\.cooldown-exempt = \[Try::Tiny\] \(--cooldown-exempt\)$/, "traced, each with its source";

    $app->write_file('bead.toml', "[install]\ncooldown-exempt = [\"Try::Tiny\"]\n");
    {
        local $ENV{BEAD_COOLDOWN} = "7d";
        is $pick->($bead, "install"), "0.32", "the environment's cooldown, bead.toml's exemption: independent keys";
        like $setting->($app->stderr, 'cooldown'), qr/^7d \(BEAD_COOLDOWN\); install\.cooldown-exempt = \[Try::Tiny\] \(\S+bead\.toml:2\)$/;
    }
    {
        local $ENV{BEAD_COOLDOWN_EXEMPT} = "";
        is $pick->($bead, "install", "--cooldown", "7d"), "0.31", "BEAD_COOLDOWN_EXEMPT set empty clears bead.toml's list";
        like $setting->($app->stderr, 'cooldown'), qr/^7d \(--cooldown\); install\.cooldown-exempt = \[\] \(BEAD_COOLDOWN_EXEMPT\)$/;
    }
    is $pick->($bead, "install", "--cooldown", "7d", "--cooldown-exempt", ""), "0.31", "--cooldown-exempt '' clears it too";
    {
        local $ENV{BEAD_COOLDOWN_EXEMPT} = "Try::Tiny";
        is $pick->($bead, "install", "--cooldown", "7d"), "0.32", "the environment's list";
        is $pick->($bead, "install", "--cooldown", "7d", "--cooldown-exempt", "Other"), "0.31", "the command line's list replaces the environment's";
        like $setting->($app->stderr, 'cooldown'), qr/install\.cooldown-exempt = \[Other\] \(--cooldown-exempt\)$/;
    }
    is $pick->($bead, "install", "--cooldown", "7d", "--cooldown-exempt", "Other"), "0.31", "and bead.toml's";
    $app->write_file('bead.toml', "[install]\ncooldown = \"7d\"\n");
    is $pick->($bead, "install", "--cooldown", "0"), "0.32", "--cooldown 0 turns it off";
    # the front ends ignore it
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->cmd_ok($bead, "carton", "install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.32$/m, "bead carton install ignores bead.toml's cooldown";

    # a script's environment run from inside the project: the command line's and the
    # environment's settings, never the project's bead.toml, though the project's install
    # in the same directory takes it
    $app->write_file('bead.toml', "[install]\ncooldown = \"7d\"\ndisable = [\"make-j\"]\n");
    $app->write_file('s.pl', "=begin cpanfile\n\n# bead_toml.t: an environment of its own (the hash names it)\nrequires 'Try::Tiny';\n\n=end cpanfile\n\n=cut\n\nuse Try::Tiny;\nprint \$Try::Tiny::VERSION;\n");
    my $script = sub {
        local $ENV{BEAD_TRACE} = 1;
        $app->cmd($bead, "run", "--refresh", "s.pl");
        is $app->exit_code, 0 or diag $app->stderr;
        $app->stdout;
    };
    is $script->(), "0.32", "a script's environment ignores bead.toml's cooldown";
    is $setting->($app->stderr, 'cooldown'), undef, "and traces no project settings";
    is $setting->($app->stderr, 'disable'), undef;
    {
        local $ENV{BEAD_COOLDOWN} = "7d";
        is $script->(), "0.31", "BEAD_COOLDOWN holds for it";
    }
    is $pick->($bead, "install"), "0.31", "the project's install takes bead.toml's";
    like $setting->($app->stderr, 'disable'), qr/^\[make-j\] \(\S+bead\.toml:3\)$/;
};

subtest 'discovery: only the one next to the cpanfile' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->write_file('bead.toml', "[install]\ntest = true\n");
    $app->path('sub/bead.toml')->spew("[install]\nbogus = 1\n");
    $app->cmd_ok($bead, "install");
    {
        local $ENV{BEAD_TRACE} = 1;
        $app->cmd_in_dir('sub', $bead, "install");
    }
    is $app->exit_code, 0, "a bead.toml without a cpanfile doesn't make a project" or diag $app->stderr;
    like $setting->($app->stderr, 'test'), qr/^true \(\S+\/bead\.toml:2\)$/, "the project's bead.toml is the one read";
    unlike $app->stderr, qr{sub/bead\.toml}, "not the one in the subdirectory";

    # --cpanfile FILE: the bead.toml next to FILE, not the invocation directory's
    $app->path('other/cpanfile.x')->spew("requires 'Try::Tiny';\n");
    $app->path('other/bead.toml')->spew("[install]\nnope = 1\n");
    $app->cmd($bead, "install", "--cpanfile", "other/cpanfile.x");
    like $app->stderr, qr{other/bead\.toml:2: unknown key `install\.nope`}, "--cpanfile: the file next to it";

    # alone, outside any project
    my $alone = Path::Tiny->tempdir(CLEANUP => 1);
    $alone->child('.git')->mkpath;
    $alone->child('bead.toml')->spew("[install]\ntest = true\n");
    local $app->{dir} = $alone;
    $app->cmd($bead, "install");
    is $app->exit_code, 2;
    like $app->stderr, qr/needs a project, and there's no cpanfile here or above/, "a bead.toml alone isn't a project";
};

done_testing;
