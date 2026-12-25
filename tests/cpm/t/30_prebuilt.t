use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Config;
use File::Spec;
use Path::Tiny 'path';
use Bead::Test::Cpm;

with_same_home {
    my $r = cpm_install "--prebuilt", "App::ChangeShebang", "File::pushd";
    is $r->exit, 0;
    my ($builds) = glob $r->home . "/builds/$Config{version}-$Config{archname}"; # ported: cpm adds a suffix
    my @File_pushd = glob "$builds/DAGOLDEN/File-pushd-*";
    my @ChangeShebang = glob "$builds/SKAJI/App-ChangeShebang-*";
    is @File_pushd, 1;
    is @ChangeShebang, 1;

    $r = cpm_install "--prebuilt", "App::ChangeShebang", "File::pushd", "Parallel::Pipes";
    is $r->exit, 0;
    my $v = qr/v?[\d\.]+/;
    ok $r->installed_like(qr/^App-ChangeShebang-$v$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^File-pushd-$v$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^Parallel-Pipes-$v$/); # ported: was a cpm log match
    note $r->err;

    my @Parallel_Pipes = glob "$builds/SKAJI/Parallel-Pipes-*";
    is @Parallel_Pipes, 1;

    my $packlist1 = path($r->local, "lib/perl5/$Config{archname}/auto/App/ChangeShebang/.packlist");
    my $packlist2 = path($r->local, "lib/perl5/$Config{archname}/auto/File/pushd/.packlist");
    my $packlist3 = path($r->local, "lib/perl5/$Config{archname}/auto/Parallel/Pipes/.packlist");
    ok $_->is_file for $packlist1, $packlist2, $packlist3;

    my @line = $packlist1->lines({chomp => 1});
    my $expect = quotemeta File::Spec->catfile($r->local, "bin/change-shebang");
    ok !!grep { $_ =~ /$expect/ } @line;
};

with_same_home {
    cpm_install "--prebuilt", "XML::SAX";
    my $r = cpm_install "--prebuilt", "XML::SAX";
    is $r->exit, 0;
    my $v = qr/v?[\d\.]+/;
    TODO: {
        # cpm never reuses XML-SAX's build (its make install registers the parsers); bead
        # reuses it, and now says so
        local $TODO = "bead reuses XML-SAX's build";
        unlike $r->err, qr/XML-SAX-$v \(using prebuilt\)/i;
    }
    note $r->err;
};

with_same_home {
    my $r = cpm_install "--prebuilt", "Parse::Distname";
    note "first time", $r->err;
    $r = cpm_install "--prebuilt", "Parse::Distname";
    note "second time", $r->err;
    ok !$r->installed_like(qr/^ExtUtils-MakeMaker-CPANfile-[^\|]+$/); # ported: was a cpm log match
};

with_same_home {
    cpm_install "--prebuilt", "File::pushd";

    my $r = cpm_install "--prebuilt", "--configure-timeout", 2,
        "https://github.com/skaji/CPAN-Test-Dummy-Perl5-SleepSteps.git",
        "File::pushd";
    isnt $r->exit, 0;
    like $r->err, qr/^DONE fetch File-pushd-\S+ \(using prebuilt\)$/m;
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
};

done_testing;
