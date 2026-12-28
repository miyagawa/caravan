# caravan: CARAVAN_EVENTS=json carries the whole run, the lines after the engine's included: a
# project install's summary, a rollout, caravan lib install's dists installed and the failed
# steps' log tails at the end; and the lookups, a module not found and a requirement
# already met
use strict;
use Test::More;
use Cwd ();
use File::Temp ();
use JSON::PP ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Caravan";
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module;\nour \$VERSION = '$version';\n1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf $makefile_pl // "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n";
    close $mf;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $good   = dist("Caravan-EvGood", "0.01");
my $broken = dist("Caravan-EvBroken", "0.01", "die 'this dist does not build';\n");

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
    $app->write_cpanfile("requires 'Caravan::EvGood', url => 'file://$good';\n");
    my $lib = Cwd::realpath($app->dir->stringify) . "/local";
    $app->cmd_ok("env", "CARAVAN_EVENTS=json:$events", $caravan, "install", "--local");
    # the summary once the rollout is done (PER-206)
    like $app->stderr, qr/^Installed 1 dist in \S+ \(built 1\)\n \+ Caravan-EvGood 0\.01\nCopied 1 dist into \Q$lib\E$/m, "the summary, the change and then the rollout, on stderr" or diag $app->stderr;
    is $app->stdout, "", "nothing on stdout";
    my $ev = events();
    my ($s) = @{ $ev->{summary} || [] };
    is_deeply [ @$s{qw(dists runtime built)} ], [ 1, 1, 1 ], "the summary's counts" or diag explain $ev->{summary};
    is_deeply $s->{added}, ["Caravan-EvGood 0.01"], "and what the snapshot gained";
    my ($r) = @{ $ev->{rolled_out} || [] };
    is $r->{lib}, $lib, "the rollout's lib";
    is_deeply [ map $_->{dist}, @{ $r->{dists} } ], ["Caravan-EvGood-0.01"], "and its dists";

    # json on stdout: every line is an event, the summary's too
    $app->cmd_ok("env", "CARAVAN_EVENTS=json", $caravan, "install");
    my @lines = split /\n/, $app->stdout;
    is_deeply [ grep !/^\{"/, @lines ], [], "nothing but JSON on stdout" or diag $app->stdout;
    ok( (grep /"event":"summary"/, @lines), "the summary is one of them");
};

subtest 'a failed rollout: no summary' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::EvGood', url => 'file://$good';\n");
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
    return 1 if Cwd::getcwd() =~ m{/builds/.+/Caravan-EvGood-0\.01\z};
    goto &$install;
};
1;
PERL
    $app->cmd("env", "PERL5OPT=-I$hook -MInstallNothing", "CARAVAN_EVENTS=json:$events", $caravan, "install", "--local");
    isnt $app->exit_code, 0, "the rollout fails";
    unlike $app->stderr, qr/^Installed \d+ dist/m, "no summary before the error" or diag $app->stderr;
    ok !events()->{summary}, "no summary event";
};

subtest 'a failed build: the failure summary' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Caravan::EvBroken', url => 'file://$broken';\n");
    $app->cmd("env", "CARAVAN_EVENTS=json:$events", $caravan, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^Configuring Caravan-EvBroken-0\.01 failed\. The end of its build log:$/m, "the tail on the terminal";
    my $ev = events();
    my ($f) = @{ $ev->{failures} || [] };
    is_deeply [ map $_->{step}, @{ $f->{failures} } ], ["Configuring Caravan-EvBroken-0.01"], "the failures event names the step" or diag explain $ev->{failures};
    like $f->{failures}[0]{log}, qr/this dist does not build/, "with its log tail";
};

subtest 'lib install: the dists installed into the lib' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd_ok("env", "CARAVAN_EVENTS=json:$events", $caravan, "lib", "install", "-L", $lib, $good);
    my ($i) = @{ events()->{installed} || [] };
    is_deeply [ @$i{qw(count lib kept)} ], [ 1, $lib, 0 ], "the installed event";
};

subtest 'lib install: lookups, a module not found and a requirement met, as events' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    # a local index whose latest Caravan::EvSat is the one installed
    my $sat = dist("Caravan-EvSat", "0.02");
    my $pan = File::Temp::tempdir(CLEANUP => 1);
    mkdir "$pan/$_" for qw(authors authors/id authors/id/L authors/id/L/LO authors/id/L/LO/LOCAL modules);
    system("cp", $sat, "$pan/authors/id/L/LO/LOCAL/") == 0 or die;
    open my $ix, "|-", "gzip -c > $pan/modules/02packages.details.txt.gz" or die;
    printf $ix "File: 02packages.details.txt\nLine-Count: 1\n\n%-40s %s  L/LO/LOCAL/%s\n", "Caravan::EvSat", "0.02", "Caravan-EvSat-0.02.tar.gz";
    close $ix or die;
    my @index = ("--default-index", "file://$pan");
    $app->cmd_ok($caravan, "lib", "install", "-L", $lib, @index, "Caravan::EvSat");

    $app->cmd("env", "CARAVAN_EVENTS=json:$events", $caravan, "lib", "install", "-L", $lib, @index, "Caravan::EvSat", "Caravan::NoSuchModule");
    isnt $app->exit_code, 0;
    my $ev = events();
    my ($s) = @{ $ev->{satisfied} || [] };
    is_deeply [ @$s{qw(module version latest)} ], [ "Caravan::EvSat", "0.02", JSON::PP::true ], "satisfied: by the installed version, the latest" or diag explain $ev->{satisfied};
    is_deeply [ map $_->{module}, @{ $ev->{resolve_failed} || [] } ], ["Caravan::NoSuchModule"], "resolve_failed";
    my @via = map $_->{via}, grep $_->{module} eq "Caravan::NoSuchModule", @{ $ev->{resolving} || [] };
    ok( scalar(@via), "resolving: where it was looked up" ) or diag explain $ev->{resolving};
};

done_testing;
