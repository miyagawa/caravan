# bead: core modules and the snapshot (PER-79, Carton #270 and #125)
use strict;
use File::Temp ();
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();

# Carton #270: a requirement newer than this perl's core goes into the artifact repository and the
# snapshot, and `bead exec` loads it ahead of core
subtest 'upgrading a core module' => sub {
    require Time::Local;
    plan skip_all => "core Time::Local is already 1.35 or newer" if $Time::Local::VERSION >= 1.35;
    my $app = cli();
    $app->write_cpanfile("requires 'Time::Local', '1.35';\n");
    $app->cmd_ok($bead, "install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Time-Local-1\.35$/m, "the upgrade is in the snapshot";
    $app->cmd_ok($bead, "exec", "perl", "-MTime::Local", "-e", 'print $Time::Local::VERSION');
    is $app->stdout, "1.35", "exec loads it ahead of core";
};

# Carton #125: core satisfies `Carp 1.22`, so the snapshot records nothing; on a perl whose
# core Carp is too old, --frozen says why it can't install it
subtest 'a core module this perl has too old' => sub {
    require Carp;
    my $app = cli();
    $app->write_cpanfile("requires 'Carp', '1.22';\n");
    $app->cmd_ok($bead, "install");
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Carp/, "core-satisfied: not in the snapshot";

    # as if deploying on an older perl: the cpanfile now wants more than this core has
    my $newer = sprintf "%.2f", $Carp::VERSION + 0.5;
    $app->write_cpanfile("requires 'Carp', '$newer';\n");
    $app->cmd($bead, "install", "--frozen");
    isnt $app->exit_code, 0, "--frozen refuses";
    like $app->stderr, qr/Carp >= \Q$newer\E .*doesn't record core modules, and this perl's core has Carp \Q$Carp::VERSION\E/, "and says why";
};

# PER-47: with `requires 'perl'`, core counts only if every perl from that one up satisfies
# it. perl 5.8.1's core Carp is 1.01, so the snapshot pins Carp for it, and exec loads the pin.
subtest 'core in every perl the cpanfile allows' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Carp', '1.22';\n");
    $app->cmd_ok($bead, "install");
    my ($pin) = $app->dir->child('cpanfile.snapshot')->slurp =~ /^  (Carp-[\d.]+)$/m;
    ok $pin, "Carp is pinned";
    $app->cmd_ok($bead, "exec", "perl", "-MCarp", "-e", 'print "Carp-$Carp::VERSION"');
    is $app->stdout, $pin, "exec loads the pin, not core's Carp";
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
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "the lock fails";
    like $app->stderr, qr/HTML-Tagset-3\.24 needs perl 5\.010001; to keep an older release: requires 'HTML::Tagset', '< 3\.24'/, "naming the release and a way out";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
    $app->write_cpanfile("requires 'perl', '5.010001';\nrequires 'HTML::Tagset', '== 3.24';\n");
    $app->cmd_ok($bead, "install");
};

# PER-35: with no version that rules it out, the lock takes the newest release that runs on
# the cpanfile's perl. HTML-Tagset-3.24 and 3.22 need 5.010001; 3.20 doesn't.
subtest 'an older release when the newest needs a newer perl' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Tagset';\n");
    $app->cmd_ok($bead, "install");
    like $app->stderr, qr/HTML-Tagset-3\.24 needs perl 5\.010001, and the cpanfile's requires 'perl' allows 5\.008001: looking for an older HTML::Tagset/, "says why";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "the newest release that fits is pinned";
    $app->cmd_ok($bead, "exec", "perl", "-MHTML::Tagset", "-e", 'print $HTML::Tagset::VERSION');
    is $app->stdout, "3.20", "and exec loads it";

    # update looks again, and lands on the same release
    $app->cmd_ok($bead, "update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "update keeps it";

    # as a dependency too: HTML::Parser asks for HTML::Tagset
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Parser';\n");
    $app->cmd_ok($bead, "install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "a dependency gets the older release";

    # a range only too-new releases fit: the lock fails, naming the newest of them
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'HTML::Tagset', '3.22';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "the lock fails";
    like $app->stderr, qr/HTML-Tagset-3\.22 needs perl 5\.010001; to keep an older release/, "naming the newest release the range allows";
};

done_testing;
