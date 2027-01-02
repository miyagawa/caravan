# caravan: caravan.toml (PER-144), a project's committed defaults for the main CLI's settings:
# [install] cooldown, cooldown-exempt, features, distroprefs, disable, enable,
# show-logs; [perl] download; [exec] keep-perl5lib. Any other key is an error naming the
# file and line; integrity, turning the audit off, force and hooks are refused
# ([[audit.ignore]] acknowledges one advisory: t/audit_ignore.t). The command line, then the
# environment (a CARAVAN_ variable for each key), win over it, each key on its own, and a
# higher layer's list replaces a lower one's (an empty one clears it). CARAVAN_TRACE says where
# each setting came from. Only the caravan.toml next to the project's cpanfile counts, only for
# the main CLI. env.json records whether the feature selection was explicit or inherited
# (from CARAVAN_FEATURES or caravan.toml).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use JSON::PP;
use Path::Tiny;

my $caravan = Caravan::Test::caravan_bin();
my $traced = sub { my($text, $key) = @_; $text =~ /^\[trace [^\]]*\] setting \Q$key\E = (.*)$/m ? $1 : undef };
my $setting = sub { $traced->($_[0], "install.$_[1]") };

subtest 'features: caravan.toml, explicit choices and what env.json records' => sub {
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
    my $env = sub { decode_json($app->dir->child('.caravan/env.json')->slurp) };
    my $toml = sub { $app->write_file('caravan.toml', "[install]\nfeatures = [$_[0]]\n") };

    $toml->('"tf"');
    {
        local $ENV{CARAVAN_TRACE} = 1;
        $app->run_ok("install");
    }
    like $setting->($app->stderr, 'features'), qr/^\[tf\] \(\S+caravan\.toml:2\)$/, "traced: from caravan.toml's line";
    is $has->(), "yes", "a plain caravan install takes caravan.toml's features";
    is_deeply [$env->()->{features}, $env->()->{features_from}], [["tf"], "caravan.toml"], "env.json: inherited from caravan.toml";

    $app->run_ok("install", "--no-features");
    is $has->(), "no", "--no-features clears them";
    is $env->()->{features_from}, "explicit";
    $app->run_ok("update");
    is $has->(), "no", "caravan update keeps an explicit selection over caravan.toml's";

    $toml->('');
    $app->run_ok("install", "--feature", "tf");
    is $has->(), "yes", "--feature replaces caravan.toml's list";
    is $env->()->{features_from}, "explicit";
    $app->run_ok("update");
    is $has->(), "yes", "and stays";

    # inherited: follows caravan.toml when it changes
    $toml->('"tf"');
    $app->run_ok("install");
    is $env->()->{features_from}, "caravan.toml";
    $toml->('');
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/caravan\.toml's features have changed since the last `caravan install`/, "exec warns";
    $app->run("run", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^caravan run: caravan\.toml's features changed since the last install; installing the project first, with cpanfile\.snapshot's versions \(features: none\)$/m, "run reinstalls";
    is $app->stdout, "no", "with caravan.toml's features now";
    is_deeply $env->()->{features}, [];
    $toml->('"tf"');
    $app->run_ok("update");
    is $has->(), "yes", "caravan update follows caravan.toml for an inherited selection";

    $toml->('"nope"');
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/caravan\.toml:2: the cpanfile has no feature 'nope' \(its features: tf\)/, "an unknown feature names the line";
};

subtest 'features: a name given twice' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nfeature 'tf', 'TF' => sub { requires 'Test::Fatal' };\n");
    $app->write_file('caravan.toml', "[install]\nfeatures = [\"tf\", \"tf\"]\n");
    $app->run_ok("install");
    is_deeply decode_json($app->dir->child('.caravan/env.json')->slurp)->{features}, ["tf"], "recorded once";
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
        $app->write_file('caravan.toml', $toml);
        $app->run("install");
        is $app->exit_code, 2, "$name: exit 2";
        like $app->stderr, $re, $name;
        ok !$app->dir->child('cpanfile.snapshot')->exists, "$name: nothing installed";
    };
    $fails->("[install]\npure-perl = false\njobs = 4\n", qr{^error: \S+/caravan\.toml:3: unknown key `install\.jobs`; \[install\] takes cooldown, cooldown-exempt, features, distroprefs, disable, enable, show-logs, configure-timeout, build-timeout, test-timeout, retries, index-max-age, pure-perl, lock-test-deps, verify-pause-signatures$}m, "an unknown key");
    $fails->("[install]\nno-integrity = true\n", qr{\S+/caravan\.toml:2: caravan\.toml can't turn off integrity checks}, "no-integrity");
    $fails->("[install]\npure-perl = false\nforce = true\n", qr{\S+/caravan\.toml:3: caravan\.toml can't make failed tests install$}m, "force");
    $fails->("[audit]\ndisable = true\n", qr{\S+/caravan\.toml:2: caravan\.toml can't turn off the audit}, "audit suppression");
    $fails->("[audit]\nignore = [\"CVE-2020-1\"]\n", qr{\S+/caravan\.toml:2: audit\.ignore must be a list of \[\[audit\.ignore\]\] tables}, "audit.ignore needs entries with a reason");
    $fails->("[hooks]\npre-install = \"make\"\n", qr{\S+/caravan\.toml:1: caravan\.toml runs no hooks or commands}, "hooks");
    $fails->("[perl]\ndownload = true\nversion = \"5.40\"\n", qr{^error: \S+/caravan\.toml:3: unknown key `perl\.version`: \.perl-version pins the perl.*; \[perl\] takes download$}m, "an unknown key in [perl]");
    $fails->("[exec]\nkeep-perl5lib = \"yes\"\n", qr{\S+/caravan\.toml:2: exec\.keep-perl5lib must be true or false, not a string}, "a bad value in [exec]");
    $fails->("[install]\nshow-logs = \"yes\"\n", qr{\S+/caravan\.toml:2: install\.show-logs must be true or false, not a string}, "a bad value");
    $fails->("[install]\nlock-test-deps = \"on\"\n", qr{\S+/caravan\.toml:2: install\.lock-test-deps must be true or false, not a string}, "a bad lock-test-deps");
    $fails->("[install\n", qr{\S+/caravan\.toml:1: }, "a TOML error");

    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr{caravan\.toml:1: }, "every project command of the main CLI reads it";

    # the front-end aliases run the main CLI's commands: Carton's and Carmel's installs are
    # project installs, which read it; cpm's and cpanm's are caravan lib installdeps, which
    # doesn't, as no caravan lib command does
    $app->write_file('caravan.toml', "[install]\njobs = 4\nfeatures = [\"nope\"]\n");
    for my $cmd (["carton", "install"], ["carmel", "install"]) {
        $app->run(@$cmd);
        isnt $app->exit_code, 0, "caravan @$cmd reads it";
        like $app->stderr, qr/caravan\.toml/, "and names it";
    }
    for my $cmd (["cpm", "install"], ["cpanm", "-L", "local", "--installdeps", "."]) {
        $app->run(@$cmd);
        is $app->exit_code, 0, "caravan @$cmd doesn't" or diag $app->stderr;
        unlike $app->stderr, qr/caravan\.toml/;
    }
};

subtest 'no install-time tests: install.test, the test options and CARAVAN_TEST' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    my $tests = qr/doesn't run dependencies' tests: caravan test-deps runs their suites \(caravan lib install -t tests outside a project\)\n\z/;
    # each command that installs refuses the test options it used to take
    for my $cmd (["install", "-t"], ["install", "--test"], ["install", "--no-test"], ["add", "--no-test", "Test::Needs"],
                 ["update", "--test"], ["update", "--no-test", "Try::Tiny"], ["remove", "--test", "Try::Tiny"], ["remove", "--no-test", "Try::Tiny"],
                 ["audit", "fix", "--test"], ["audit", "fix", "--no-test"], ["audit", "--fix", "--test"], ["run", "--test", "-e1"], ["run", "--no-test", "-e1"]) {
        $app->run(@$cmd);
        is $app->exit_code, 2, "caravan @$cmd: exit 2";
        my $name = $cmd->[0] eq 'audit' ? 'audit fix' : $cmd->[0];
        like $app->stderr, qr/^error: caravan \Q$name\E $tests/, "caravan @$cmd: says where tests run" or diag $app->stderr;
    }
    $app->run("install", "-f");
    is $app->exit_code, 2, "caravan install -f";
    is $app->stderr, "error: -f only meant installing despite failed tests, which caravan install doesn't run\n";
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
    is $app->dir->child('cpanfile.snapshot')->slurp, $snapshot, "and the snapshot";
    # caravan add --test still names the cpanfile's test section
    $app->run_ok("add", "--test", "Test::Needs");
    like $app->dir->child('cpanfile')->slurp, qr/^\s*requires 'Test::Needs';$/m;
    # CARAVAN_TEST: ignored, with a warning from the commands that install
    {
        local $ENV{CARAVAN_TEST} = 1;
        $app->run_ok("install");
        like $app->stderr, qr/^warning: CARAVAN_TEST is ignored: caravan install doesn't run dependencies' tests; run caravan test-deps$/m, "CARAVAN_TEST gets a warning";
        $app->run_ok("list");
        unlike $app->stderr, qr/CARAVAN_TEST/, "not from a command that doesn't install";
    }
    $app->run_ok("install");
    unlike $app->stderr, qr/CARAVAN_TEST/;
    $app->write_file('caravan.toml', "[install]\ntest = true\n");
    $app->run("install");
    is $app->exit_code, 2, "install.test";
    like $app->stderr, qr{^error: \S+/caravan\.toml:2: install\.test is gone: caravan install doesn't test dependencies; caravan test-deps does, and lock-test-deps = true pins what their tests need$}m;
};

subtest 'CARAVAN_FEATURES: between the command line and caravan.toml' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nfeature 'tf', 'TF' => sub { requires 'Test::Fatal' };\n");
    $app->write_file('caravan.toml', "[install]\nfeatures = []\n");
    my $env = sub { decode_json($app->dir->child('.caravan/env.json')->slurp) };
    local $ENV{CARAVAN_TRACE} = 1;
    {
        local $ENV{CARAVAN_FEATURES} = "tf";
        $app->run_ok("install");
        is $setting->($app->stderr, 'features'), "[tf] (CARAVAN_FEATURES)", "CARAVAN_FEATURES wins over caravan.toml";
        is_deeply [$env->()->{features}, $env->()->{features_from}], [["tf"], "CARAVAN_FEATURES"], "env.json: inherited from CARAVAN_FEATURES";
        $app->run_ok("install", "--no-features");
        is $setting->($app->stderr, 'features'), "[] (--no-features)", "--no-features over CARAVAN_FEATURES";
        $app->run_ok("install");
    }
    $app->run("exec", "perl", "-e1");
    like $app->stderr, qr/caravan\.toml's features have changed since the last `caravan install`/, "an inherited selection follows CARAVAN_FEATURES going away";
    {
        local $ENV{CARAVAN_FEATURES} = "";
        $app->write_file('caravan.toml', "[install]\nfeatures = [\"tf\"]\n");
        $app->run_ok("install");
        is $setting->($app->stderr, 'features'), "[] (CARAVAN_FEATURES)", "set empty, it clears caravan.toml's";
        local $ENV{CARAVAN_FEATURES} = "nope";
        $app->run("install");
        like $app->stderr, qr/CARAVAN_FEATURES: the cpanfile has no feature 'nope' \(its features: tf\)/, "an unknown feature names the variable";
    }
};

subtest 'the other settings: caravan.toml, the environment, the command line' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    $app->write_file('caravan.toml', <<'TOML');
[install]
disable = ["make-j"]
show-logs = true

[perl]
download = false

[exec]
keep-perl5lib = true
TOML
    local $ENV{CARAVAN_TRACE} = 1;
    $app->run_ok("install");
    my $err = $app->stderr;
    like $setting->($err, 'disable'), qr/^\[make-j\] \(\S+caravan\.toml:2\)$/, "disable";
    like $setting->($err, 'show-logs'), qr/^true \(\S+caravan\.toml:3\)$/, "show-logs";
    like $traced->($err, 'perl.download'), qr/^false \(\S+caravan\.toml:6\)$/, "perl.download";
    {
        local $ENV{CARAVAN_DISABLE} = "";
        local $ENV{CARAVAN_SHOW_LOGS} = 0;
        $app->run_ok("install");
        $err = $app->stderr;
        is $setting->($err, 'disable'), "[] (CARAVAN_DISABLE)", "CARAVAN_DISABLE set empty clears its list";
        is $setting->($err, 'show-logs'), "false (CARAVAN_SHOW_LOGS)", "CARAVAN_SHOW_LOGS wins over caravan.toml";
        $app->run_ok("install", "--show-logs");
        is $setting->($app->stderr, 'show-logs'), "true (--show-logs)", "--show-logs wins over CARAVAN_SHOW_LOGS";
    }

    # exec.keep-perl5lib: the shell's PERL5LIB stays, unless CARAVAN_KEEP_PERL5LIB=0
    my $lib = Path::Tiny->tempdir;
    $lib->child("Undeclared.pm")->spew("package Undeclared; 1;\n");
    my $probe = 'print eval { require Undeclared; 1 } ? "kept" : "dropped"';
    local $ENV{PERL5LIB} = "$lib";
    $app->run_ok("exec", "perl", "-e", $probe);
    is $app->stdout, "kept", "caravan.toml keeps the shell's PERL5LIB";
    like $traced->($app->stderr, 'exec.keep-perl5lib'), qr/^true \(\S+caravan\.toml:9\)$/;
    {
        local $ENV{CARAVAN_KEEP_PERL5LIB} = 0;
        $app->run_ok("exec", "perl", "-e", $probe);
        is $app->stdout, "dropped", "CARAVAN_KEEP_PERL5LIB=0 wins over it";
        is $traced->($app->stderr, 'exec.keep-perl5lib'), "false (CARAVAN_KEEP_PERL5LIB)";
    }

    # perl.download = false: a missing pinned perl is an error, not a download
    $app->write_file('.perl-version', "5.6.2\n");
    $app->run("install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/perl 5\.6\.2 isn't installed and \S+caravan\.toml:6 sets perl\.download = false/, "and says where it's off";
    unlike $app->stderr, qr/installing it/, "without trying a download";
    $app->dir->child('.perl-version')->remove;

    # the aliases: caravan carton install is caravan install --local, with caravan.toml's settings
    $app->run_ok("carton", "install");
    isnt $traced->($app->stderr, 'install.show-logs'), undef, "caravan carton install traces caravan.toml's settings";
};

subtest 'the cooldown and its exemptions' => sub {
    # Try::Tiny from a stand-in for public CPAN (Caravan::Test::Web), the project's and the
    # script's, dated as CPAN dates them: 0.32 on 2024-08-16, 0.31 on 2021-11-23. The clock
    # stands three days after 0.32's release, so a 7d cooldown takes 0.31
    my $web = Caravan::Test::Web->new;
    $web->release('Try-Tiny', '0.31', date => '2021-11-23T05:03:47');
    $web->release('Try-Tiny', '0.32', date => '2024-08-16T22:25:06');
    $web->public_index;
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    local $ENV{CARAVAN_COOLDOWN_NOW} = 1723847106 + 3 * 86400;
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    my $pick = sub {
        $app->dir->child('cpanfile.snapshot')->remove;
        local $ENV{CARAVAN_TRACE} = 1;
        $app->cmd_ok(@_);
        $app->dir->child('cpanfile.snapshot')->slurp =~ /^  Try-Tiny-(\S+)$/m ? $1 : '';
    };
    $app->write_file('caravan.toml', "[install]\ncooldown = \"7d\"\n");
    is $pick->($caravan, "install"), "0.31", "caravan.toml's cooldown";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr{^    pathname: C/CA/CARAVANTEST/Try-Tiny-0\.31\.tar\.gz$}m, "from the stand-in";
    like $setting->($app->stderr, 'cooldown'), qr/^7d \(\S+caravan\.toml:2\); install\.cooldown-exempt = \[\] \(default\)$/, "traced";

    is $pick->($caravan, "install", "--cooldown-exempt", "Try::Tiny"), "0.32", "caravan.toml's cooldown, the command line's exemption";
    like $setting->($app->stderr, 'cooldown'), qr/^7d \(\S+caravan\.toml:2\); install\.cooldown-exempt = \[Try::Tiny\] \(--cooldown-exempt\)$/, "traced, each with its source";

    $app->write_file('caravan.toml', "[install]\ncooldown-exempt = [\"Try::Tiny\"]\n");
    {
        local $ENV{CARAVAN_COOLDOWN} = "7d";
        is $pick->($caravan, "install"), "0.32", "the environment's cooldown, caravan.toml's exemption: independent keys";
        like $setting->($app->stderr, 'cooldown'), qr/^7d \(CARAVAN_COOLDOWN\); install\.cooldown-exempt = \[Try::Tiny\] \(\S+caravan\.toml:2\)$/;
    }
    {
        local $ENV{CARAVAN_COOLDOWN_EXEMPT} = "";
        is $pick->($caravan, "install", "--cooldown", "7d"), "0.31", "CARAVAN_COOLDOWN_EXEMPT set empty clears caravan.toml's list";
        like $setting->($app->stderr, 'cooldown'), qr/^7d \(--cooldown\); install\.cooldown-exempt = \[\] \(CARAVAN_COOLDOWN_EXEMPT\)$/;
    }
    is $pick->($caravan, "install", "--cooldown", "7d", "--cooldown-exempt", ""), "0.31", "--cooldown-exempt '' clears it too";
    {
        local $ENV{CARAVAN_COOLDOWN_EXEMPT} = "Try::Tiny";
        is $pick->($caravan, "install", "--cooldown", "7d"), "0.32", "the environment's list";
        is $pick->($caravan, "install", "--cooldown", "7d", "--cooldown-exempt", "Other"), "0.31", "the command line's list replaces the environment's";
        like $setting->($app->stderr, 'cooldown'), qr/install\.cooldown-exempt = \[Other\] \(--cooldown-exempt\)$/;
    }
    is $pick->($caravan, "install", "--cooldown", "7d", "--cooldown-exempt", "Other"), "0.31", "and caravan.toml's";
    $app->write_file('caravan.toml', "[install]\ncooldown = \"7d\"\n");
    is $pick->($caravan, "install", "--cooldown", "0"), "0.32", "--cooldown 0 turns it off";
    # the aliases run the main CLI: caravan carton install takes it too
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->run_ok("carton", "install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.31$/m, "caravan carton install takes caravan.toml's cooldown";

    # a script's environment run from inside the project: the command line's and the
    # environment's settings, never the project's caravan.toml, though the project's install
    # in the same directory takes it
    $app->write_file('caravan.toml', "[install]\ncooldown = \"7d\"\ndisable = [\"make-j\"]\n");
    $app->write_file('s.pl', "=begin cpanfile\n\n# caravan_toml.t: an environment of its own (the hash names it)\nrequires 'Try::Tiny';\n\n=end cpanfile\n\n=cut\n\nuse Try::Tiny;\nprint \$Try::Tiny::VERSION;\n");
    my $script = sub {
        local $ENV{CARAVAN_TRACE} = 1;
        $app->run("run", "--refresh", "s.pl");
        is $app->exit_code, 0 or diag $app->stderr;
        $app->stdout;
    };
    is $script->(), "0.32", "a script's environment ignores caravan.toml's cooldown";
    is $setting->($app->stderr, 'cooldown'), undef, "and traces no project settings";
    is $setting->($app->stderr, 'disable'), undef;
    {
        local $ENV{CARAVAN_COOLDOWN} = "7d";
        is $script->(), "0.31", "CARAVAN_COOLDOWN holds for it";
    }
    is $pick->($caravan, "install"), "0.31", "the project's install takes caravan.toml's";
    like $setting->($app->stderr, 'disable'), qr/^\[make-j\] \(\S+caravan\.toml:3\)$/;
};

subtest 'discovery: only the one next to the cpanfile' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->write_file('caravan.toml', "[install]\nshow-logs = true\n");
    $app->path('sub/caravan.toml')->spew("[install]\nbogus = 1\n");
    $app->run_ok("install");
    {
        local $ENV{CARAVAN_TRACE} = 1;
        $app->run_in_dir('sub', "install");
    }
    is $app->exit_code, 0, "a caravan.toml without a cpanfile doesn't make a project" or diag $app->stderr;
    like $setting->($app->stderr, 'show-logs'), qr/^true \(\S+\/caravan\.toml:2\)$/, "the project's caravan.toml is the one read";
    unlike $app->stderr, qr{sub/caravan\.toml}, "not the one in the subdirectory";

    # --cpanfile FILE: the caravan.toml next to FILE, not the invocation directory's
    $app->path('other/cpanfile.x')->spew("requires 'Try::Tiny';\n");
    $app->path('other/caravan.toml')->spew("[install]\nnope = 1\n");
    $app->run("install", "--cpanfile", "other/cpanfile.x");
    like $app->stderr, qr{other/caravan\.toml:2: unknown key `install\.nope`}, "--cpanfile: the file next to it";

    # alone, outside any project
    my $alone = Path::Tiny->tempdir(CLEANUP => 1);
    $alone->child('.git')->mkpath;
    $alone->child('caravan.toml')->spew("[install]\nshow-logs = true\n");
    local $app->{dir} = $alone;
    $app->run("install");
    is $app->exit_code, 2;
    like $app->stderr, qr/needs a project, and there's no cpanfile here or above/, "a caravan.toml alone isn't a project";
};

done_testing;
