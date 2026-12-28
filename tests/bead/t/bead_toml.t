# bead: bead.toml (PER-144), a project's committed defaults for the main CLI's settings:
# [install] cooldown, cooldown-exempt, features, distroprefs, disable,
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
use Bead::Test::CLI 'bead';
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
        $app->run("exec", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
        $app->stdout;
    };
    my $env = sub { decode_json($app->dir->child('.bead/env.json')->slurp) };
    my $toml = sub { $app->write_file('bead.toml', "[install]\nfeatures = [$_[0]]\n") };

    $toml->('"tf"');
    {
        local $ENV{BEAD_TRACE} = 1;
        $app->run_ok("install");
    }
    like $setting->($app->stderr, 'features'), qr/^\[tf\] \(\S+bead\.toml:2\)$/, "traced: from bead.toml's line";
    is $has->(), "yes", "a plain bead install takes bead.toml's features";
    is_deeply [$env->()->{features}, $env->()->{features_from}], [["tf"], "bead.toml"], "env.json: inherited from bead.toml";

    $app->run_ok("install", "--no-features");
    is $has->(), "no", "--no-features clears them";
    is $env->()->{features_from}, "explicit";
    $app->run_ok("update");
    is $has->(), "no", "bead update keeps an explicit selection over bead.toml's";

    $toml->('');
    $app->run_ok("install", "--feature", "tf");
    is $has->(), "yes", "--feature replaces bead.toml's list";
    is $env->()->{features_from}, "explicit";
    $app->run_ok("update");
    is $has->(), "yes", "and stays";

    # inherited: follows bead.toml when it changes
    $toml->('"tf"');
    $app->run_ok("install");
    is $env->()->{features_from}, "bead.toml";
    $toml->('');
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/bead\.toml's features have changed since the last `bead install`/, "exec warns";
    $app->run("run", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^bead run: bead\.toml's features changed since the last install; installing the project first, with cpanfile\.snapshot's versions \(features: none\)$/m, "run reinstalls";
    is $app->stdout, "no", "with bead.toml's features now";
    is_deeply $env->()->{features}, [];
    $toml->('"tf"');
    $app->run_ok("update");
    is $has->(), "yes", "bead update follows bead.toml for an inherited selection";

    $toml->('"nope"');
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/bead\.toml:2: the cpanfile has no feature 'nope' \(its features: tf\)/, "an unknown feature names the line";
};

subtest 'features: a name given twice' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nfeature 'tf', 'TF' => sub { requires 'Test::Fatal' };\n");
    $app->write_file('bead.toml', "[install]\nfeatures = [\"tf\", \"tf\"]\n");
    $app->run_ok("install");
    is_deeply decode_json($app->dir->child('.bead/env.json')->slurp)->{features}, ["tf"], "recorded once";
    $app->run("exec", "perl", "-e1");
    is $app->stderr, "", "exec finds the install up to date";
    $app->run("run", "perl", "-e1");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/installing the project first/, "run doesn't install again";
};

subtest 'unknown and refused keys' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my $fails = sub {
        my($toml, $re, $name) = @_;
        $app->write_file('bead.toml', $toml);
        $app->run("install");
        is $app->exit_code, 2, "$name: exit 2";
        like $app->stderr, $re, $name;
        ok !$app->dir->child('cpanfile.snapshot')->exists, "$name: nothing installed";
    };
    $fails->("[install]\npure-perl = false\njobs = 4\n", qr{^error: \S+/bead\.toml:3: unknown key `install\.jobs`; \[install\] takes cooldown, cooldown-exempt, features, distroprefs, disable, show-logs, configure-timeout, build-timeout, test-timeout, retries, index-max-age, pure-perl, lock-test-deps$}m, "an unknown key");
    $fails->("[install]\nno-integrity = true\n", qr{\S+/bead\.toml:2: bead\.toml can't turn off integrity checks}, "no-integrity");
    $fails->("[install]\npure-perl = false\nforce = true\n", qr{\S+/bead\.toml:3: bead\.toml can't make failed tests install$}m, "force");
    $fails->("[audit]\ndisable = true\n", qr{\S+/bead\.toml:2: bead\.toml can't turn off the audit}, "audit suppression");
    $fails->("[audit]\nignore = [\"CVE-2020-1\"]\n", qr{\S+/bead\.toml:2: audit\.ignore must be a list of \[\[audit\.ignore\]\] tables}, "audit.ignore needs entries with a reason");
    $fails->("[hooks]\npre-install = \"make\"\n", qr{\S+/bead\.toml:1: bead\.toml runs no hooks or commands}, "hooks");
    $fails->("[perl]\ndownload = true\nversion = \"5.40\"\n", qr{^error: \S+/bead\.toml:3: unknown key `perl\.version`: \.perl-version pins the perl.*; \[perl\] takes download$}m, "an unknown key in [perl]");
    $fails->("[exec]\nkeep-perl5lib = \"yes\"\n", qr{\S+/bead\.toml:2: exec\.keep-perl5lib must be true or false, not a string}, "a bad value in [exec]");
    $fails->("[install]\nshow-logs = \"yes\"\n", qr{\S+/bead\.toml:2: install\.show-logs must be true or false, not a string}, "a bad value");
    $fails->("[install]\nlock-test-deps = \"on\"\n", qr{\S+/bead\.toml:2: install\.lock-test-deps must be true or false, not a string}, "a bad lock-test-deps");
    $fails->("[install\n", qr{\S+/bead\.toml:1: }, "a TOML error");

    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr{bead\.toml:1: }, "every project command of the main CLI reads it";

    # the front-end aliases run the main CLI's commands, which read it
    $app->write_file('bead.toml', "[install]\njobs = 4\nfeatures = [\"nope\"]\n");
    for my $cmd (["carton", "install"], ["cpm", "install"], ["cpanm", "-L", "local", "--installdeps", "."]) {
        $app->run(@$cmd);
        isnt $app->exit_code, 0, "bead @$cmd reads it";
        like $app->stderr, qr/bead\.toml/, "and names it";
    }
};

subtest 'no install-time tests: install.test, the test options and BEAD_TEST' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    my $tests = qr/doesn't run dependencies' tests: bead test-deps runs their suites \(bead lib install -t tests outside a project\)\n\z/;
    # each command that installs refuses the test options it used to take
    for my $cmd (["install", "-t"], ["install", "--test"], ["install", "--no-test"], ["add", "--no-test", "Test::Needs"],
                 ["update", "--test"], ["update", "--no-test", "Try::Tiny"], ["remove", "--test", "Try::Tiny"], ["remove", "--no-test", "Try::Tiny"],
                 ["audit", "--fix", "--test"], ["audit", "--fix", "--no-test"], ["run", "--test", "-e1"], ["run", "--no-test", "-e1"]) {
        $app->run(@$cmd);
        is $app->exit_code, 2, "bead @$cmd: exit 2";
        my $name = $cmd->[0] eq 'audit' ? 'audit --fix' : $cmd->[0];
        like $app->stderr, qr/^error: bead \Q$name\E $tests/, "bead @$cmd: says where tests run" or diag $app->stderr;
    }
    $app->run("install", "-f");
    is $app->exit_code, 2, "bead install -f";
    is $app->stderr, "error: -f only meant installing despite failed tests, which bead install doesn't run\n";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
    is $app->dir->child('cpanfile.snapshot')->slurp, $snapshot, "and the snapshot";
    # bead add --test still names the cpanfile's test section
    $app->run_ok("add", "--test", "Test::Needs");
    like $app->dir->child('cpanfile')->slurp, qr/^\s*requires 'Test::Needs';$/m;
    # BEAD_TEST: ignored, with a warning from the commands that install
    {
        local $ENV{BEAD_TEST} = 1;
        $app->run_ok("install");
        like $app->stderr, qr/^warning: BEAD_TEST is ignored: bead install doesn't run dependencies' tests; run bead test-deps$/m, "BEAD_TEST gets a warning";
        $app->run_ok("list");
        unlike $app->stderr, qr/BEAD_TEST/, "not from a command that doesn't install";
    }
    $app->run_ok("install");
    unlike $app->stderr, qr/BEAD_TEST/;
    $app->write_file('bead.toml', "[install]\ntest = true\n");
    $app->run("install");
    is $app->exit_code, 2, "install.test";
    like $app->stderr, qr{^error: \S+/bead\.toml:2: install\.test is gone: bead install doesn't test dependencies; bead test-deps does, and lock-test-deps = true pins what their tests need$}m;
};

subtest 'BEAD_FEATURES: between the command line and bead.toml' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nfeature 'tf', 'TF' => sub { requires 'Test::Fatal' };\n");
    $app->write_file('bead.toml', "[install]\nfeatures = []\n");
    my $env = sub { decode_json($app->dir->child('.bead/env.json')->slurp) };
    local $ENV{BEAD_TRACE} = 1;
    {
        local $ENV{BEAD_FEATURES} = "tf";
        $app->run_ok("install");
        is $setting->($app->stderr, 'features'), "[tf] (BEAD_FEATURES)", "BEAD_FEATURES wins over bead.toml";
        is_deeply [$env->()->{features}, $env->()->{features_from}], [["tf"], "BEAD_FEATURES"], "env.json: inherited from BEAD_FEATURES";
        $app->run_ok("install", "--no-features");
        is $setting->($app->stderr, 'features'), "[] (--no-features)", "--no-features over BEAD_FEATURES";
        $app->run_ok("install");
    }
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/bead\.toml's features have changed since the last `bead install`/, "an inherited selection follows BEAD_FEATURES going away";
    {
        local $ENV{BEAD_FEATURES} = "";
        $app->write_file('bead.toml', "[install]\nfeatures = [\"tf\"]\n");
        $app->run_ok("install");
        is $setting->($app->stderr, 'features'), "[] (BEAD_FEATURES)", "set empty, it clears bead.toml's";
        local $ENV{BEAD_FEATURES} = "nope";
        $app->run("install");
        like $app->stderr, qr/BEAD_FEATURES: the cpanfile has no feature 'nope' \(its features: tf\)/, "an unknown feature names the variable";
    }
};

subtest 'the other settings: bead.toml, the environment, the command line' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    $app->write_file('bead.toml', <<'TOML');
[install]
disable = ["make-j"]
show-logs = true

[perl]
download = false

[exec]
keep-perl5lib = true
TOML
    local $ENV{BEAD_TRACE} = 1;
    $app->run_ok("install");
    my $err = $app->stderr;
    like $setting->($err, 'disable'), qr/^\[make-j\] \(\S+bead\.toml:2\)$/, "disable";
    like $setting->($err, 'show-logs'), qr/^true \(\S+bead\.toml:3\)$/, "show-logs";
    like $traced->($err, 'perl.download'), qr/^false \(\S+bead\.toml:6\)$/, "perl.download";
    {
        local $ENV{BEAD_DISABLE} = "";
        local $ENV{BEAD_SHOW_LOGS} = 0;
        $app->run_ok("install");
        $err = $app->stderr;
        is $setting->($err, 'disable'), "[] (BEAD_DISABLE)", "BEAD_DISABLE set empty clears its list";
        is $setting->($err, 'show-logs'), "false (BEAD_SHOW_LOGS)", "BEAD_SHOW_LOGS wins over bead.toml";
        $app->run_ok("install", "--show-logs");
        is $setting->($app->stderr, 'show-logs'), "true (--show-logs)", "--show-logs wins over BEAD_SHOW_LOGS";
    }

    # exec.keep-perl5lib: the shell's PERL5LIB stays, unless BEAD_KEEP_PERL5LIB=0
    my $lib = Path::Tiny->tempdir;
    $lib->child("Undeclared.pm")->spew("package Undeclared; 1;\n");
    my $probe = 'print eval { require Undeclared; 1 } ? "kept" : "dropped"';
    local $ENV{PERL5LIB} = "$lib";
    $app->run_ok("exec", "perl", "-e", $probe);
    is $app->stdout, "kept", "bead.toml keeps the shell's PERL5LIB";
    like $traced->($app->stderr, 'exec.keep-perl5lib'), qr/^true \(\S+bead\.toml:9\)$/;
    {
        local $ENV{BEAD_KEEP_PERL5LIB} = 0;
        $app->run_ok("exec", "perl", "-e", $probe);
        is $app->stdout, "dropped", "BEAD_KEEP_PERL5LIB=0 wins over it";
        is $traced->($app->stderr, 'exec.keep-perl5lib'), "false (BEAD_KEEP_PERL5LIB)";
    }

    # perl.download = false: a missing pinned perl is an error, not a download
    $app->write_file('.perl-version', "5.6.2\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/perl 5\.6\.2 isn't installed and \S+bead\.toml:6 sets perl\.download = false/, "and says where it's off";
    unlike $app->stderr, qr/installing it/, "without trying a download";
    $app->dir->child('.perl-version')->remove;

    # the aliases: bead carton install is bead install --local, with bead.toml's settings
    $app->run_ok("carton", "install");
    isnt $traced->($app->stderr, 'install.show-logs'), undef, "bead carton install traces bead.toml's settings";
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
    # the aliases run the main CLI: bead carton install takes it too
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->run_ok("carton", "install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.31$/m, "bead carton install takes bead.toml's cooldown";

    # a script's environment run from inside the project: the command line's and the
    # environment's settings, never the project's bead.toml, though the project's install
    # in the same directory takes it
    $app->write_file('bead.toml', "[install]\ncooldown = \"7d\"\ndisable = [\"make-j\"]\n");
    $app->write_file('s.pl', "=begin cpanfile\n\n# bead_toml.t: an environment of its own (the hash names it)\nrequires 'Try::Tiny';\n\n=end cpanfile\n\n=cut\n\nuse Try::Tiny;\nprint \$Try::Tiny::VERSION;\n");
    my $script = sub {
        local $ENV{BEAD_TRACE} = 1;
        $app->run("run", "--refresh", "s.pl");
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
    $app->write_file('bead.toml', "[install]\nshow-logs = true\n");
    $app->path('sub/bead.toml')->spew("[install]\nbogus = 1\n");
    $app->run_ok("install");
    {
        local $ENV{BEAD_TRACE} = 1;
        $app->run_in_dir('sub', "install");
    }
    is $app->exit_code, 0, "a bead.toml without a cpanfile doesn't make a project" or diag $app->stderr;
    like $setting->($app->stderr, 'show-logs'), qr/^true \(\S+\/bead\.toml:2\)$/, "the project's bead.toml is the one read";
    unlike $app->stderr, qr{sub/bead\.toml}, "not the one in the subdirectory";

    # --cpanfile FILE: the bead.toml next to FILE, not the invocation directory's
    $app->path('other/cpanfile.x')->spew("requires 'Try::Tiny';\n");
    $app->path('other/bead.toml')->spew("[install]\nnope = 1\n");
    $app->run("install", "--cpanfile", "other/cpanfile.x");
    like $app->stderr, qr{other/bead\.toml:2: unknown key `install\.nope`}, "--cpanfile: the file next to it";

    # alone, outside any project
    my $alone = Path::Tiny->tempdir(CLEANUP => 1);
    $alone->child('.git')->mkpath;
    $alone->child('bead.toml')->spew("[install]\nshow-logs = true\n");
    local $app->{dir} = $alone;
    $app->run("install");
    is $app->exit_code, 2;
    like $app->stderr, qr/needs a project, and there's no cpanfile here or above/, "a bead.toml alone isn't a project";
};

done_testing;
