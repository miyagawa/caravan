# bead: with lock-test-deps, the test-only pins another OS needs survive an install here.
# A dist's test requirements can depend on the OS, and no entry records a test edge, so
# this machine doesn't reach them. They're the old snapshot's entries that nothing reaches
# from the cpanfile: kept, with what they require, until a full `bead update`, or until the
# setting is turned off. Here the other OS's pins are hand-made entries. The releases are a
# stand-in CPAN (Bead::Test::Web).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::Web;

my $web = Bead::Test::Web->new;
$web->release('Bead-TP-Dep', '1.0');
$web->release('Bead-TP-App', '1.0', requires => { 'Bead::TP::Dep' => 0 }, test_requires => { 'Bead::TP::TestOnly' => 0 });
$web->release('Bead-TP-TestOnly', '1.0');
$web->release('Bead-TP-Other', '1.0', requires => { 'Bead::TP::Dep' => 0 });
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $on = "[install]\nlock-test-deps = true\n";
my $pins = sub { [ $_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^  (Bead-TP-\S+)$/mg ] };
# an entry as another OS would have written it
my $entry = sub {
    my($name, $version, %requires) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    "  $name-$version\n    pathname: B/BE/BEADTEST/$name-$version.tar.gz\n    provides:\n      $pkg $version\n    requirements:\n"
      . join("", map "      $_ $requires{$_}\n", sort keys %requires) . "      ExtUtils::MakeMaker 0\n";
};
my $project = sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::TP::App';\n");
    $app->write_file('bead.toml', $on);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-TestOnly-1.0)], "installed, with its test pin" or diag $app->stderr;
    $app;
};
my @here = qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-TestOnly-1.0);

subtest "another OS's test-only pins stay" => sub {
    my $app = $project->();
    my $snapfile = $app->dir->child('cpanfile.snapshot');
    # Linux's: Bead-TP-LinuxTest for some dist's tests there, and what it requires
    $snapfile->append($entry->('Bead-TP-LinuxTest', '1.0', 'Bead::TP::LinuxDep' => 0) . $entry->('Bead-TP-LinuxDep', '1.0'));
    for my $run (1, 2) {
        $app->run_ok("install");
        is_deeply $pins->($app), [qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-LinuxDep-1.0 Bead-TP-LinuxTest-1.0 Bead-TP-TestOnly-1.0)], "run $run: kept, with what it requires" or diag $app->stderr;
        unlike $app->stderr, qr/Linux/, "run $run: nothing is said to change";
    }
    $app->run_ok("install", "--frozen");

    # bead add keeps them; bead remove drops what the removed requirement reached, and only that
    $app->run_ok("add", "Bead::TP::Other");
    is_deeply $pins->($app), [qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-LinuxDep-1.0 Bead-TP-LinuxTest-1.0 Bead-TP-Other-1.0 Bead-TP-TestOnly-1.0)], "bead add keeps them" or diag $app->stderr;
    $app->run_ok("remove", "Bead::TP::Other");
    is_deeply $pins->($app), [qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-LinuxDep-1.0 Bead-TP-LinuxTest-1.0 Bead-TP-TestOnly-1.0)], "bead remove drops the removed module's dist, and keeps them" or diag $app->stderr;
    like $app->stderr, qr/^ - Bead-TP-Other /m;

    # a full update lets them go: the other OS pins its own again on its next install
    $app->run_ok("update");
    is_deeply $pins->($app), \@here, "a full update drops them" or diag $app->stderr;
    like $app->stderr, qr/^ - Bead-TP-LinuxTest /m;
};

subtest 'an orphan the new snapshot has another release of is replaced' => sub {
    my $app = $project->();
    $app->dir->child('cpanfile.snapshot')->append($entry->('Bead-TP-TestOnly', '0.9'));
    $app->run_ok("install");
    is_deeply $pins->($app), \@here, "the older release of this OS's test pin goes" or diag $app->stderr;
};

subtest 'off: orphans go, and a recorded edge still keeps a runtime pin' => sub {
    my $app = $project->();
    my $snapfile = $app->dir->child('cpanfile.snapshot');
    # an orphan, and a pin another OS reaches through an edge it recorded on Bead-TP-Dep
    my $snap = $snapfile->slurp . $entry->('Bead-TP-LinuxTest', '1.0') . $entry->('Bead-TP-WinRuntime', '1.0');
    $snap =~ s/^(  Bead-TP-Dep-1\.0\n(?:    .*\n)*?    requirements:\n)/$1      Bead::TP::WinRuntime 0\n/m or die "no Bead-TP-Dep requirements";
    $snapfile->spew($snap);
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-LinuxTest-1.0 Bead-TP-TestOnly-1.0 Bead-TP-WinRuntime-1.0)], "on: both stay" or diag $app->stderr;
    $app->dir->child('bead.toml')->remove;
    $app->run_ok("install");
    is_deeply $pins->($app), [qw(Bead-TP-App-1.0 Bead-TP-Dep-1.0 Bead-TP-WinRuntime-1.0)], "off: the test-only entries go, the other OS's among them; its runtime pin stays" or diag $app->stderr;
    like $snapfile->slurp, qr/^  Bead-TP-Dep-1\.0\n(?:    .*\n)*?      Bead::TP::WinRuntime 0$/m, "with the edge to it";
};

done_testing;
