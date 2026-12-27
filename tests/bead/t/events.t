# bead: BEAD_EVENTS=json carries the whole run, the front ends' lines after the engine's
# included: a project install's summary, a rollout, cpm's "N distributions installed." and the
# failed steps' log tails at the end; and the lookups, a module not found and a requirement
# already met
use strict;
use Test::More;
use Cwd ();
use File::Temp ();
use JSON::PP ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Bead";
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '$version'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf $makefile_pl // "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n";
    close $mf;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $good   = dist("Bead-EvGood", "0.01");
my $broken = dist("Bead-EvBroken", "0.01", "die 'this dist does not build';\n");

my $events = File::Temp->new;
# the events of one command, by name
sub events {
    my %by;
    open my $fh, "<", $events->filename or die $!;
    while (<$fh>) {
        my $e = JSON::PP::decode_json($_);
        push @{ $by{$e->{event}} }, $e;
    }
    truncate $events->filename, 0;
    \%by;
}

subtest 'a project install: the summary, and a rollout' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::EvGood', url => 'file://$good';\n");
    my $lib = Cwd::realpath($app->dir->stringify) . "/local";
    $app->cmd_ok("env", "BEAD_EVENTS=json:$events", $bead, "install", "--local");
    # the summary once the rollout is done (PER-206)
    like $app->stderr, qr/^Installed 1 dist in \S+ \(built 1\)\n \+ Bead-EvGood 0\.01\nCopied 1 dist into \Q$lib\E$/m, "the summary, the change and then the rollout, on stderr" or diag $app->stderr;
    is $app->stdout, "", "nothing on stdout";
    my $ev = events();
    my ($s) = @{ $ev->{summary} || [] };
    is_deeply [ @$s{qw(dists runtime built)} ], [ 1, 1, 1 ], "the summary's counts" or diag explain $ev->{summary};
    is_deeply $s->{added}, ["Bead-EvGood 0.01"], "and what the snapshot gained";
    my ($r) = @{ $ev->{rolled_out} || [] };
    is $r->{lib}, $lib, "the rollout's lib";
    is_deeply [ map $_->{dist}, @{ $r->{dists} } ], ["Bead-EvGood-0.01"], "and its dists";

    # json on stdout: every line is an event, the summary's too
    $app->cmd_ok("env", "BEAD_EVENTS=json", $bead, "install");
    my @lines = split /\n/, $app->stdout;
    is_deeply [ grep !/^\{"/, @lines ], [], "nothing but JSON on stdout" or diag $app->stdout;
    ok( (grep /"event":"summary"/, @lines), "the summary is one of them");
};

subtest 'a failed rollout: no summary' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::EvGood', url => 'file://$good';\n");
    # the rollout's ExtUtils::Install puts nothing in place
    my $hook = $app->dir->child('hook');
    $hook->mkpath;
    $hook->child('InstallNothing.pm')->spew(<<'PERL');
package InstallNothing;
use strict;
use Cwd ();
use ExtUtils::Install ();
no warnings 'redefine';
my $install = \&ExtUtils::Install::install;
*ExtUtils::Install::install = sub {
    return 1 if Cwd::getcwd() =~ m{/builds/.+/Bead-EvGood-0\.01\z};
    goto &$install;
};
1;
PERL
    $app->cmd("env", "PERL5OPT=-I$hook -MInstallNothing", "BEAD_EVENTS=json:$events", $bead, "install", "--local");
    isnt $app->exit_code, 0, "the rollout fails";
    unlike $app->stderr, qr/^Installed \d+ dist/m, "no summary before the error" or diag $app->stderr;
    ok !events()->{summary}, "no summary event";
};

subtest 'a failed build: the failure summary' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::EvBroken', url => 'file://$broken';\n");
    $app->cmd("env", "BEAD_EVENTS=json:$events", $bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^---> Configuring Bead-EvBroken-0\.01 failed\. The end of its build log:$/m, "the tail on the terminal";
    my $ev = events();
    my ($f) = @{ $ev->{failures} || [] };
    is_deeply [ map $_->{step}, @{ $f->{failures} } ], ["Configuring Bead-EvBroken-0.01"], "the failures event names the step" or diag explain $ev->{failures};
    like $f->{failures}[0]{log}, qr/this dist does not build/, "with its log tail";
};

subtest 'cpm: the dists installed into the lib' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd_ok("env", "BEAD_EVENTS=json:$events", $bead, "cpm", "install", "-L", $lib, $good);
    like $app->stderr, qr/^1 distribution installed\.$/m, "cpm's line on the terminal";
    my ($i) = @{ events()->{installed} || [] };
    is_deeply [ @$i{qw(count lib kept)} ], [ 1, $lib, 0 ], "the installed event";
};

subtest 'cpm: lookups, a module not found and a requirement met, as events' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "BEAD_EVENTS=json:$events", $bead, "cpm", "install", "-L", $lib, "Carp~1.0", "Bead::NoSuchModule");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^DONE install Carp, you already have \S+$/m, "cpm's line for the met requirement";
    like $app->stderr, qr/^FAIL resolve Bead::NoSuchModule$/m, "and for the missing module";
    my $ev = events();
    my ($s) = @{ $ev->{satisfied} || [] };
    is_deeply [ @$s{qw(module latest)} ], [ "Carp", JSON::PP::false ], "satisfied: by the installed version" or diag explain $ev->{satisfied};
    like $s->{version}, qr/^\d/, "which it names";
    is_deeply [ map $_->{module}, @{ $ev->{resolve_failed} || [] } ], ["Bead::NoSuchModule"], "resolve_failed";
    my @via = map $_->{via}, grep $_->{module} eq "Bead::NoSuchModule", @{ $ev->{resolving} || [] };
    ok( (grep $_ eq "metadb", @via), "resolving: where it was looked up" ) or diag explain $ev->{resolving};
};

done_testing;
