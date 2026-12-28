# caravan: a snapshot pin that a new requirement rules out is dropped for a release that fits,
# also when the artifact repository has no build of either. The snapshot pins
# Caravan-Test-Tiny-1; then Caravan::Test::Strict, which needs Tiny >= 2, is added, with the
# builds gone. The pin used to be built again for the new requirement: `carmel install`
# failed with "Can't find an artifact for Caravan::Test::Tiny => 2" and `caravan add` with
# "didn't install". Carmel drops the pin and installs the newer release (its cpanm search
# cascades past the snapshot's index). The releases come from a darkpan.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);

local $ENV{CARAVAN_NO_AUDIT} = 1;

sub release {
    my ($dir, $name, $module, $version, $prereqs) = @_;
    my $build = $dir->child("build/$name");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $build->child($path)->parent->mkpath;
    my $req = join ', ', map "'$_'", @{ $prereqs || [] };
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path", PREREQ_PM => { $req });\n});
    $build->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name.tar.gz"), $name) == 0 or die;
}

# a darkpan with Tiny 1 and 2 and Strict, and a project whose snapshot pins Tiny-1, its
# builds removed
sub project {
    my $app = cli(clean => 1);
    my $dir = $app->dir;
    release($dir, "Caravan-Test-Tiny-1", 'Caravan::Test::Tiny', 1);
    release($dir, "Caravan-Test-Tiny-2", 'Caravan::Test::Tiny', 2);
    release($dir, "Caravan-Test-Strict-1", 'Caravan::Test::Strict', 1, ['Caravan::Test::Tiny' => 2]);
    my $index = sub {
        my $text = "File: 02packages.details.txt\nLine-Count: " . @_ . "\n\n" . join "", map { sprintf("%-40s %s  %s\n", @$_[0, 1], "L/LO/LOCAL/$$_[2].tar.gz") } @_;
        $dir->child("darkpan/modules")->mkpath;
        gzip \$text => $dir->child("darkpan/modules/02packages.details.txt.gz")->stringify or die $GzipError;
    };
    $index->([qw(Caravan::Test::Tiny 1 Caravan-Test-Tiny-1)]);

    $app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Tiny', '== 1';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Tiny-1$/m, "the snapshot pins Tiny-1";
    # Tiny 2 is out, and Strict needs it
    $index->([qw(Caravan::Test::Strict 1 Caravan-Test-Strict-1)], [qw(Caravan::Test::Tiny 2 Caravan-Test-Tiny-2)]);
    $dir->child('.state')->remove_tree({ safe => 0 });
    $app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Tiny';\n");
    $app;
}

sub check {
    my ($app, $what) = @_;
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    like $snapshot, qr/^  Caravan-Test-Tiny-2$/m, "$what: Tiny-2 for Strict";
    unlike $snapshot, qr/^  Caravan-Test-Tiny-1$/m, "$what: the pin is gone";
    like $snapshot, qr/^  Caravan-Test-Strict-1$/m, "$what: Strict is in the snapshot";
}

subtest 'caravan add' => sub {
    my $app = project();
    $app->run_ok("add", "Caravan::Test::Strict");
    check($app, "caravan add");
};

subtest 'caravan install' => sub {
    my $app = project();
    $app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Caravan::Test::Tiny';\nrequires 'Caravan::Test::Strict';\n");
    $app->run_ok("install");
    check($app, "caravan install");
};

done_testing;
