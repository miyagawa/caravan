use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);

use Test::More;
use Bead::Test::Cpm;

use HTTP::Tinyish;
use CPAN::Meta::YAML;
use Path::Tiny ();

my $latest = do {
    my $url = 'https://cpanmetadb.plackperl.org/v1.0/package/Parallel::Pipes';
    my $res = HTTP::Tinyish->new->get($url);
    die "$res->{status} $res->{reason}, $url\n" if !$res->{success};
    my $yaml = CPAN::Meta::YAML->read_string($res->{content});
    $yaml->[0]{version};
};

note "latest Parallel::Pipes is $latest";

# test for up to date
with_same_local {
    my $r = cpm_install "Parallel::Pipes\@$latest";
    is $r->exit, 0;
    ok $r->installed_like(qr/^\QParallel-Pipes-$latest\E$/); # ported: was a cpm log match

    $r = cpm_install 'Parallel::Pipes';
    is $r->exit, 0;
    like $r->out . $r->err, qr/\QParallel::Pipes\E is up to date/; # ported: was cpm's DONE line

    $r = cpm_install 'Parallel::Pipes@0.102';
    is $r->exit, 0;
    ok $r->installed_like(qr/^Parallel-Pipes-0\.102$/); # ported: was a cpm log match

    $r = cpm_install 'Parallel::Pipes';
    is $r->exit, 0;
    ok $r->installed_like(qr/^\QParallel-Pipes-$latest\E$/); # ported: was a cpm log match
};

# test for reinstall
with_same_local {
    my $r = cpm_install 'Parallel::Pipes';
    is $r->exit, 0;
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match

    $r = cpm_install '--reinstall', 'Parallel::Pipes';
    is $r->exit, 0;
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
};

with_same_local {
    my $r = cpm_install 'Parallel::Pipes@0.102';
    is $r->exit, 0;

    # if version_range is specified,
    # we install Parallel::Pipes only if latest version does not satisfy the version_range
    my $version_range = '> 0.100';
    $r = cpm_install "Parallel::Pipes~$version_range";
    is $r->exit, 0;
    is_deeply [$r->installed], [], 'keeps 0.102'; # ported: was cpm's DONE line

    # if current local version == A, and resolved **latest** version == B, and A > B,
    # then we do not install version B
    my $index = Path::Tiny->tempfile;
    $index->append("test index\n\n");
    $index->append("Parallel::Pipes  0.101  S/SK/SKAJI/Parallel-Pipes-0.101.tar.gz\n");
    $r = cpm_install "-r", "02package,$index,https://cpan.metacpan.org", "Parallel::Pipes";
    is $r->exit, 0;
    is_deeply [$r->installed], [], 'keeps 0.102'; # ported: was cpm's DONE line

    my $cpanfile = Path::Tiny->tempfile;
    $cpanfile->append("requires 'Parallel::Pipes', '0.101';\n");
    $r = cpm_install "--cpanfile", $cpanfile;
    is $r->exit, 0;
    is_deeply [$r->installed], [], 'nothing to install'; # ported: was 'All requirements are satisfied'

    $r = cpm_install "--cpanfile", $cpanfile, "--reinstall";
    is $r->exit, 0;
    ok $r->installed_like(qr/^Parallel-Pipes-[^\|]+$/); # ported: was a cpm log match
};

done_testing;
