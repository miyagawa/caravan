# caravan: core modules and the snapshot (PER-79, Carton #270 and #125)
use strict;
use File::Temp ();
use JSON::PP ();
use Module::CoreList ();
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;


my $caravan = Caravan::Test::caravan_bin();
# this perl's core versions, as caravan counts core (a newer copy in site_perl doesn't count)
my %core = %{ $Module::CoreList::version{$]} };

# a stand-in CPAN whose Time::Local, 99.0, is newer than any perl's core, so the subtests
# that need CPAN's latest above core don't depend on what CPAN has now
my $web = Caravan::Test::Web->new;
$web->release('Time-Local', '99.0');
my $mirror = $web->mirror;

# Carton #270: a requirement newer than this perl's core goes into the artifact repository and the
# snapshot, and `caravan exec` loads it ahead of core
subtest 'upgrading a core module' => sub {
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Time::Local', '99.0';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Time-Local-99\.0$/m, "the upgrade is in the snapshot";
    $app->run_ok("exec", "perl", "-MTime::Local", "-e", 'print $Time::Local::VERSION');
    is $app->stdout, "99.0", "exec loads it ahead of core";
};

# a requirement core satisfies is left to core: nothing is built or announced for it, even when
# CPAN has a newer release (cpanm's "Foo is up to date." belongs to explicit targets)
subtest 'a core-satisfied requirement is quiet' => sub {
    my $app = cli(clean => 1);   # an empty build cache: a cached build would hide a rebuild
    $app->write_cpanfile("requires 'Digest::SHA';\nrequires 'Carp';\nrequires 'Try::Tiny';\n");
    $app->run_ok("install");
    unlike $app->stdout . $app->stderr, qr/up to date|You have|Digest-SHA|Carp-/, "nothing said or built for core modules";
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/^  (?:Digest-SHA|Carp)-/m, "and nothing in the snapshot";
};

# Carton #125: core satisfies `Carp 1.22`, so the snapshot records nothing; on a perl whose
# core Carp is too old, --frozen says why it can't install it
subtest 'a core module this perl has too old' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Carp', '1.22';\n");
    $app->run_ok("install");
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Carp/, "core-satisfied: not in the snapshot";

    # as if deploying on an older perl: the cpanfile now wants more than this core has
    my $newer = sprintf "%.2f", $core{Carp} + 0.5;
    $app->write_cpanfile("requires 'Carp', '$newer';\n");
    $app->run("install", "--frozen");
    isnt $app->exit_code, 0, "--frozen refuses";
    like $app->stderr, qr/Carp >= \Q$newer\E .*doesn't record core modules, and this perl's core has Carp \Q$core{Carp}\E/, "and says why";
};

# the first install (no snapshot yet) leaves a requirement core satisfies with core, as later
# installs do, though CPAN's latest (the stand-in's 99.0) is newer than this perl's core: only
# Carmel takes the latest for it
subtest 'core satisfies it: the first install keeps core, not CPAN\'s latest' => sub {
    local $ENV{CARAVAN_TEST_WEB} = $web->dir;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Time::Local';\n");
    $app->run_ok("install");
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Time-Local/, "not in the snapshot";
};

# PER-47: with `requires 'perl'`, core counts only if every perl from that one up satisfies
# it. perl 5.8.1's core Carp is 1.01, so the snapshot pins Carp for it. exec loads the pin, or
# this perl's core Carp when that's newer (core_over_pin.t)
subtest 'core in every perl the cpanfile allows' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Carp', '1.22';\n");
    $app->run_ok("install");
    my ($pin) = $app->dir->child('cpanfile.snapshot')->slurp =~ /^  (Carp-[\d.]+)$/m;
    ok $pin, "Carp is pinned";
    $app->run_ok("exec", "perl", "-MCarp", "-e", 'print "Carp-$Carp::VERSION"');
    (my $pinned = $pin) =~ s/^Carp-//;
    my $want = version->parse($core{Carp}) > version->parse($pinned) ? "Carp-$core{Carp}" : $pin;
    is $app->stdout, $want, "exec loads the newer of the pin and core's Carp";
};

# PER-47: the engine counts core as the lock does. It counted this perl's core, so on an empty
# artifact repository it skipped what Params::Util needs below 5.8.1's core (Scalar-List-Utils, IPC::Cmd), and
# the lock asked for them in more engine rounds, until one failed
subtest 'an empty artifact repository builds what the oldest perl lacks, in one round' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Params::Util';\n");
    {
        # the harness sets CARAVAN_HOME for each command: env sets the empty one after it
        local $ENV{CARAVAN_TRACE} = 1;
        $app->cmd_ok("env", "CARAVAN_HOME=" . File::Temp::tempdir(CLEANUP => 1), $caravan, "install");
    }
    my @runs = $app->stderr =~ /\] engine run$/mg;
    is scalar @runs, 1, "one engine round";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Scalar-List-Utils-/m, "Scalar-List-Utils is pinned";
};

# PER-47: a release that needs a newer perl than the cpanfile's requires 'perl' fails the lock,
# naming it (HTML-Tagset-3.24 needs 5.010001); one the range allows is written
subtest 'a release needing a newer perl than the cpanfile allows' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Tagset', '== 3.24';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "the lock fails";
    like $app->stderr, qr/HTML-Tagset-3\.24 needs perl 5\.010001; to skip it: requires 'HTML::Tagset', '< 3\.24'/, "naming the release and a way out";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
    $app->write_cpanfile("requires 'perl', '5.010001';\nrequires 'HTML::Tagset', '== 3.24';\n");
    $app->run_ok("install");
};

# a release whose META needs a newer perl than the cpanfile's fails the lock, before it's
# configured, with the line that keeps an older one: HTML-Tagset-3.24 needs 5.010001, and
# nothing older is picked for it. The releases are a stand-in CPAN's (Caravan::Test::Web),
# with CPAN's versions and perl requirements, so 3.24 stays the newest
subtest 'the newest needs a newer perl' => sub {
    my $tagset = Caravan::Test::Web->new;
    $tagset->release('HTML-Tagset', '3.20');
    $tagset->release('HTML-Tagset', $_, perl => '5.010001') for '3.22', '3.24';
    $tagset->release('HTML-Parser', '3.83', requires => { 'HTML::Tagset' => '3' });
    local $ENV{CARAVAN_TEST_WEB} = $tagset->dir;
    my $mirror = "mirror '" . $tagset->mirror . "';\n";
    my $app = cli(clean => 1);
    my $home = File::Temp::tempdir(CLEANUP => 1);
    my $events = File::Temp->new;
    # the harness sets CARAVAN_HOME for each command: env sets the empty one after it
    my $run = sub { $app->cmd("env", "CARAVAN_HOME=$home", "CARAVAN_EVENTS=json:$events", "CARAVAN_TRACE=1", $caravan, @_) };
    my $built = sub {
        my %built;
        open my $fh, "<", $events->filename or die $!;
        while (<$fh>) {
            my $e = eval { JSON::PP::decode_json($_) } or next;
            $built{$e->{dist}} = $e->{how} if $e->{event} eq 'finished';
        }
        truncate $events->filename, 0;
        \%built;
    };
    my $fails = sub {
        my($what) = @_;
        isnt $app->exit_code, 0, "$what: the lock fails";
        like $app->stderr, qr/^  HTML-Tagset-3\.24 needs perl 5\.010001; to skip it: requires 'HTML::Tagset', '< 3\.24';$/m, "$what: naming the release and a way out" or diag $app->stderr;
        unlike $app->stderr, qr/HTML-Tagset-3\.2[02]/, "$what: no older release is tried";
        ok !$app->dir->child('cpanfile.snapshot')->exists, "$what: no snapshot is written";
    };

    $app->write_cpanfile($mirror . "requires 'perl', '5.008001';\nrequires 'HTML::Tagset';\n");
    $run->("install");
    $fails->("a requirement");
    my @runs = $app->stderr =~ /\] engine run$/mg;
    is scalar @runs, 1, "one engine round";
    my $b = $built->();
    ok !$b->{'HTML-Tagset-3.24'}, "3.24 isn't built" or diag explain $b;

    # the line it gives: 3.22 needs 5.010001 too, and says so in turn
    $app->write_cpanfile($mirror . "requires 'perl', '5.008001';\nrequires 'HTML::Tagset', '< 3.24';\n");
    $run->("install");
    isnt $app->exit_code, 0, "< 3.24: fails";
    like $app->stderr, qr/^  HTML-Tagset-3\.22 needs perl 5\.010001; to skip it: requires 'HTML::Tagset', '< 3\.22';$/m, "on 3.22" or diag $app->stderr;
    $app->write_cpanfile($mirror . "requires 'perl', '5.008001';\nrequires 'HTML::Tagset', '< 3.22';\n");
    $run->("install");
    is $app->exit_code, 0, "< 3.22: the lock takes 3.20" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "and pins it";
    $app->dir->child('cpanfile.snapshot')->remove;

    # as a dependency too: HTML::Parser asks for HTML::Tagset
    $app->write_cpanfile($mirror . "requires 'perl', '5.008001';\nrequires 'HTML::Parser';\n");
    $run->("install");
    $fails->("a dependency");
    $built->();

    # a too-new release already in the artifact repository (3.24, built for a project on a
    # newer perl) fails the lock too, by its MYMETA
    $app->write_cpanfile($mirror . "requires 'perl', '5.010001';\nrequires 'HTML::Tagset';\n");
    $run->("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.24$/m, "3.24 is built for perl 5.010001";
    $built->();
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->write_cpanfile($mirror . "requires 'perl', '5.008001';\nrequires 'HTML::Tagset';\n");
    $run->("install");
    $fails->("a build");
    $b = $built->();
    ok !%$b, "nothing is built" or diag explain $b;
};

# a cpanfile's requires 'perl' as cpm's --target-perl (from cpm's 11_target_perl.t and
# 14_perl_req.t): core counts as that perl's and every later one's. Module::Build left core
# in 5.22, so 5.10.1 pins it; parent came into core in 5.10.1, so HTTP::Tinyish needs it for
# 5.8.5 and not for 5.10.1; no HTTP::Tinyish runs on 5.8.0, and nothing is installed
subtest "requires 'perl': core as that perl has it" => sub {
    my $pinned = sub { my $s = $_[0]->dir->child('cpanfile.snapshot'); [ $s->exists ? $s->slurp =~ /^  (\S+)-[^-\s]+$/mg : () ] };
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.010001';\nrequires 'Module::Build';\n");
    $app->run_ok("install");
    ok +(grep $_ eq 'Module-Build', @{$pinned->($app)}), "Module::Build, core in 5.10.1 and not later: pinned" or diag explain $pinned->($app);

    $app = cli();
    $app->write_cpanfile("requires 'perl', '5.008005';\nrequires 'HTTP::Tinyish';\n");
    $app->run_ok("install");
    ok +(grep $_ eq 'parent', @{$pinned->($app)}), "5.8.5: parent is pinned" or diag explain $pinned->($app);

    # a new project: an existing snapshot keeps a pin that still fits
    $app = cli();
    $app->write_cpanfile("requires 'perl', '5.010001';\nrequires 'HTTP::Tinyish';\n");
    $app->run_ok("install");
    ok +(grep $_ eq 'HTTP-Tinyish', @{$pinned->($app)}), "5.10.1: HTTP::Tinyish" or diag explain $pinned->($app);
    ok !(grep $_ eq 'parent', @{$pinned->($app)}), "and not parent, core there" or diag explain $pinned->($app);

    my $old = cli();
    $old->write_cpanfile("requires 'perl', '5.008';\nrequires 'HTTP::Tinyish';\n");
    $old->run("install");
    isnt $old->exit_code, 0, "5.8.0: HTTP::Tinyish doesn't run on it";
    like $old->stderr, qr/^  HTTP-Tinyish-\S+ needs perl \S+; to skip it: requires 'HTTP::Tinyish', '< \S+';$/m or diag $old->stderr;
    unlike $old->stderr, qr/^ \+ HTTP-Tiny/m, "neither HTTP::Tiny nor HTTP::Tinyish is installed";
    ok !$old->dir->child('cpanfile.snapshot')->exists, "and no snapshot is written";
};

# requires 'perl' sets the floor the snapshot is for: Carp is 1.40 in perl 5.24, so `Carp
# 1.45` pins CPAN's Carp, even on a perl whose own core Carp is newer than that release
subtest "a core module older than the requirement on the floor perl" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.024';\nrequires 'Carp', '1.45';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Carp-1\.\d+$/m, "the snapshot pins CPAN's Carp";
};

done_testing;
