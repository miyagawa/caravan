# caravan: `caravan run --with` in a project whose snapshot has a package in two dists at different
# versions (Log::Message::Handlers is in Log-Message 0.08 and Log-Message-Simple 0.10): each
# dist keeps its version, and the shared package isn't held to both.
# The releases come from a darkpan.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

delete $ENV{CARAVAN_PERL};
local $ENV{CARAVAN_NO_AUDIT} = 1;

my $app = cli(clean => 1);
my $dir = $app->dir;

# $files: { module => version }, the first one the dist's NAME
sub release {
    my ($name, $files, $prereqs) = @_;
    my $build = $dir->child("build/$name");
    my ($main) = @{ $files->[0] };
    (my $main_path = "lib/$main.pm") =~ s{::}{/}g;
    for my $f (@$files) {
        my ($module, $version) = @$f;
        (my $path = "lib/$module.pm") =~ s{::}{/}g;
        $build->child($path)->parent->mkpath;
        $build->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    }
    my $args = $prereqs ? ", PREREQ_PM => { " . join(', ', map "'$_' => '$prereqs->{$_}'", sort keys %$prereqs) . " }" : '';
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$main", VERSION_FROM => "$main_path"$args);\n});
    my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name.tar.gz"), $name) == 0 or die;
}
sub index_of {
    my $text = "File: 02packages.details.txt\nLine-Count: " . @_ . "\n\n" . join '', map { sprintf("%-40s %s  %s\n", @$_[0, 1], "L/LO/LOCAL/$$_[2].tar.gz") } @_;
    $dir->child('darkpan/modules')->mkpath;
    gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;
}

# both ship Caravan::Test::Log::Handlers, at their own versions
release("Caravan-Test-Log-1", [['Caravan::Test::Log', 1], ['Caravan::Test::Log::Handlers', 1]]);
release("Caravan-Test-Log-Simple-2", [['Caravan::Test::Log::Simple', 2], ['Caravan::Test::Log::Handlers', 2]], { 'Caravan::Test::Log' => 0 });
release("Caravan-Test-Extra-1", [['Caravan::Test::Extra', 1]]);
index_of(
    ['Caravan::Test::Extra', 1, 'Caravan-Test-Extra-1'],
    ['Caravan::Test::Log', 1, 'Caravan-Test-Log-1'],
    ['Caravan::Test::Log::Handlers', 2, 'Caravan-Test-Log-Simple-2'],
    ['Caravan::Test::Log::Simple', 2, 'Caravan-Test-Log-Simple-2'],
);

$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Log::Simple';\n");
$app->run_ok("install");
my $snapshot = $app->dir->child("cpanfile.snapshot")->slurp;
like $snapshot, qr/Caravan-Test-Log-1\n.*?provides:\n(?: +\S+ \S+\n)*? +Caravan::Test::Log::Handlers 1\n/s, "the snapshot has the package in Caravan-Test-Log-1";
like $snapshot, qr/Caravan-Test-Log-Simple-2\n.*?provides:\n(?: +\S+ \S+\n)*? +Caravan::Test::Log::Handlers 2\n/s, "and in Caravan-Test-Log-Simple-2";

$app->run("run", "--with", "Caravan::Test::Extra", "-e", 'require Caravan::Test::Extra; require Caravan::Test::Log::Simple; print "ok\n"');
is $app->exit_code, 0, "--with installs" or diag $app->stderr;
unlike $app->stderr, qr/satisfies every requirement/, "a package two dists provide isn't held to both versions";
is $app->stdout, "ok\n", "and runs with the project's modules and the extra";
is $app->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

done_testing;
