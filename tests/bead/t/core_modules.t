# bead: core modules and the snapshot (PER-79, Carton #270 and #125)
use strict;
use File::Temp ();
use JSON::PP ();
use Module::CoreList ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';


my $bead = Bead::Test::bead_bin();
# this perl's core versions, as bead counts core (a newer copy in site_perl doesn't count)
my %core = %{ $Module::CoreList::version{$]} };

# Carton #270: a requirement newer than this perl's core goes into the artifact repository and the
# snapshot, and `bead exec` loads it ahead of core
subtest 'upgrading a core module' => sub {
    plan skip_all => "core Time::Local is already 1.35 or newer" if $core{'Time::Local'} >= 1.35;
    my $app = cli();
    $app->write_cpanfile("requires 'Time::Local', '1.35';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Time-Local-1\.35$/m, "the upgrade is in the snapshot";
    $app->run_ok("exec", "perl", "-MTime::Local", "-e", 'print $Time::Local::VERSION');
    is $app->stdout, "1.35", "exec loads it ahead of core";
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
# installs do, though CPAN's latest is newer than this perl's core (Time::Local 1.35 is newer
# than core's before perl 5.40): only Carmel takes the latest for it
subtest 'core satisfies it: the first install keeps core, not CPAN\'s latest' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Time::Local';\n");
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
        # the harness sets BEAD_HOME for each command: env sets the empty one after it
        local $ENV{BEAD_TRACE} = 1;
        $app->cmd_ok("env", "BEAD_HOME=" . File::Temp::tempdir(CLEANUP => 1), $bead, "install");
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
    like $app->stderr, qr/HTML-Tagset-3\.24 needs perl 5\.010001; to keep an older release: requires 'HTML::Tagset', '< 3\.24'/, "naming the release and a way out";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
    $app->write_cpanfile("requires 'perl', '5.010001';\nrequires 'HTML::Tagset', '== 3.24';\n");
    $app->run_ok("install");
};

# PER-35: with no version that rules it out, the lock takes the newest release that runs on
# the cpanfile's perl. HTML-Tagset-3.24 and 3.22 need 5.010001; 3.20 doesn't. Their META says
# so before they're built: on an empty artifact repository, neither is built, in one engine round.
subtest 'an older release when the newest needs a newer perl' => sub {
    my $app = cli();
    my $home = File::Temp::tempdir(CLEANUP => 1);
    my $events = File::Temp->new;
    # the harness sets BEAD_HOME for each command: env sets the empty one after it
    my $run = sub { $app->cmd_ok("env", "BEAD_HOME=$home", "BEAD_EVENTS=json:$events", "BEAD_TRACE=1", $bead, @_) };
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

    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Tagset';\n");
    $run->("install");
    like $app->stderr, qr/^Skipping HTML-Tagset-3\.24 for HTML::Tagset: it needs perl 5\.010001, and the cpanfile's requires 'perl' allows 5\.008001; using HTML-Tagset-3\.20$/m, "says why";
    my @runs = $app->stderr =~ /\] engine run$/mg;
    is scalar @runs, 1, "one engine round";
    my $b = $built->();
    ok $b->{'HTML-Tagset-3.20'}, "3.20 is built";
    ok !$b->{'HTML-Tagset-3.24'} && !$b->{'HTML-Tagset-3.22'}, "the releases that need a newer perl aren't" or diag explain $b;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "the newest release that fits is pinned";
    $run->("exec", "perl", "-MHTML::Tagset", "-e", 'print $HTML::Tagset::VERSION');
    is $app->stdout, "3.20", "and exec loads it";

    # update looks again, and lands on the same release, with no engine round
    $run->("update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "update keeps it";
    unlike $app->stderr, qr/\] engine run$/m, "nothing to build";

    # as a dependency too: HTML::Parser asks for HTML::Tagset
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Parser';\n");
    $run->("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "a dependency gets the older release";
    $b = $built->();
    ok !$b->{'HTML-Tagset-3.24'} && !$b->{'HTML-Tagset-3.22'}, "without building the newer ones" or diag explain $b;

    # a range only too-new releases fit: the lock fails before building one, naming the range
    # and the oldest perl a release in it needs
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Tagset', '3.22';\n");
    $app->cmd("env", "BEAD_HOME=$home", "BEAD_EVENTS=json:$events", $bead, "install");
    isnt $app->exit_code, 0, "the lock fails";
    like $app->stderr, qr/^error: no release of HTML::Tagset satisfies >= 3\.22 and runs on perl 5\.008001, the cpanfile's requires 'perl'; the oldest needs perl 5\.010001$/m, "naming the range and the perl it needs" or diag $app->stderr;
    unlike $app->stderr, qr/to keep an older release/, "not after building one";
    $b = $built->();
    ok !$b->{'HTML-Tagset-3.24'} && !$b->{'HTML-Tagset-3.22'}, "nothing in the range is built" or diag explain $b;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";

    # a too-new release already in the artifact repository (3.24, built for a project on a
    # newer perl) isn't what the lock takes: the newest that fits, with no engine round
    $app->write_cpanfile("requires 'perl', '5.010001';\nrequires 'HTML::Tagset';\n");
    $run->("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.24$/m, "3.24 is built for perl 5.010001";
    $built->();
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Tagset';\n");
    $run->("install");
    unlike $app->stderr, qr/\] engine run$/m, "no engine round";
    unlike $app->stderr, qr/needs perl 5\.010001, and the cpanfile's requires 'perl' allows \S+: looking for an older/, "the check after the build has nothing to say";
    $b = $built->();
    ok !%$b, "nothing is built" or diag explain $b;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "and the release that fits is pinned";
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
    isnt $old->exit_code, 0, "5.8.0: no HTTP::Tinyish runs on it";
    like $old->stderr, qr/no release of HTTP::Tinyish satisfies any version and runs on perl 5\.008, the cpanfile's requires 'perl'/ or diag $old->stderr;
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
